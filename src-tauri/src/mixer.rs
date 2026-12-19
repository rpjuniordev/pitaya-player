//! Núcleo do motor do Pitaya: mistura os stems, aplica solo/mute, toca o metrônomo
//! e a contagem inicial. Não depende de placa de som nem do Tauri, então dá para testar.
//!
//! O `Renderer` é chamado pela thread de áudio (ver `output.rs`) e preenche um buffer
//! estéreo intercalado (L, R, L, R...). Tudo que o usuário muda chega por comandos.

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

/// Taxa de amostragem dos stems (o script de análise sempre gera 44100 Hz).
pub const SRC_RATE: f64 = 44100.0;
/// Batidas por compasso (por enquanto, só 4/4).
const COMPASSO: isize = 4;

pub struct Track {
    /// Estéreo intercalado a 44100 Hz, em 16 bits: metade da memória do Editor (que usa f32).
    pub data: Vec<i16>,
}

const DE_I16: f32 = 1.0 / 32768.0;

pub struct Song {
    pub tracks: Vec<Track>,
    pub frames: usize,
    /// Instantes das batidas, em segundos.
    pub beats: Vec<f64>,
    pub bpm: f64,
    /// Índice (em `beats`) da batida que é o "1" do compasso.
    pub first_beat_idx: usize,
}

impl Song {
    pub fn new(tracks: Vec<Track>, beats: Vec<f64>, bpm: f64, first_beat_idx: usize) -> Self {
        let frames = tracks.iter().map(|t| t.data.len() / 2).max().unwrap_or(0);
        Song { tracks, frames, beats, bpm, first_beat_idx }
    }

    pub fn duration_s(&self) -> f64 {
        self.frames as f64 / SRC_RATE
    }
}

/// Aviso de voz: quando (em segundos da música) a voz começa e qual áudio toca.
pub struct Cue {
    /// Negativo = não cabe antes da parte (ex.: Intro em 0:00); só toca como anúncio do play.
    pub time_s: f64,
    /// Início da parte anunciada, em segundos.
    pub parte_s: f64,
    /// Estéreo intercalado a 44100 Hz.
    pub clip: Arc<Vec<f32>>,
}

pub enum Cmd {
    /// Solta a música atual. Vem antes de decodificar a próxima, para não ter duas na memória.
    Unload,
    Load(Arc<Song>),
    /// Substitui a lista de avisos de voz (ordem qualquer).
    Cues(Vec<Cue>),
    /// Falas "1, 2, 3, 4" da contagem inicial (vazio = só os cliques).
    Contagem(Vec<Arc<Vec<f32>>>),
    Guide { on: bool, gain: f32 },
    /// `count_in` = quantas batidas de contagem antes de começar (0 = sem contagem).
    Play { count_in: u32 },
    Pause,
    Seek(f64),
    Track { index: usize, gain: f32, mute: bool, solo: bool },
    Metronome { on: bool, gain: f32 },
    /// Volume geral das faixas: multiplica o de cada uma. Não mexe no metrônomo nem na voz.
    Master(f32),
    /// Clique mais agudo no tempo 1 (desligado: todos os cliques iguais).
    Accent(bool),
    /// Troca qual batida é o "1" do compasso, sem recarregar a música.
    FirstBeat(usize),
}

/// Estado que a interface lê (sem travar a thread de áudio).
pub struct Shared {
    position: AtomicU64,
    duration: AtomicU64,
    playing: AtomicBool,
    counting: AtomicBool,
    erro: Mutex<Option<String>>,
}

impl Shared {
    pub fn new() -> Self {
        Shared {
            position: AtomicU64::new(0f64.to_bits()),
            duration: AtomicU64::new(0f64.to_bits()),
            playing: AtomicBool::new(false),
            counting: AtomicBool::new(false),
            erro: Mutex::new(None),
        }
    }
    pub fn position_s(&self) -> f64 {
        f64::from_bits(self.position.load(Ordering::Relaxed))
    }
    pub fn duration_s(&self) -> f64 {
        f64::from_bits(self.duration.load(Ordering::Relaxed))
    }
    pub fn playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }
    pub fn counting(&self) -> bool {
        self.counting.load(Ordering::Relaxed)
    }
    /// Problema ao abrir a saída de som (a thread de áudio nunca passa por aqui).
    pub fn definir_erro(&self, e: Option<String>) {
        if let Ok(mut g) = self.erro.lock() {
            *g = e;
        }
    }
    pub fn erro(&self) -> Option<String> {
        self.erro.lock().ok().and_then(|g| g.clone())
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

struct Voice {
    clip: Arc<Vec<f32>>,
    pos: f64,
}

struct Click {
    phase: f32,
    inc: f32,
    n: u32,
    total: u32,
    amp: f32,
}

/// Em que barra (par estéreo do `render_barras`) cada som é misturado.
#[derive(Default)]
pub struct Barras {
    pub faixas: Vec<usize>,
    pub metronomo: usize,
    pub guia: usize,
}

pub struct Renderer {
    rx: Receiver<Cmd>,
    shared: Arc<Shared>,
    out_rate: f64,
    song: Option<Arc<Song>>,
    gains: Vec<f32>,
    mutes: Vec<bool>,
    solos: Vec<bool>,
    master: f32,
    /// continua valendo quando outra música é carregada
    barras: Barras,
    metro_on: bool,
    metro_gain: f32,
    accent_on: bool,
    first_beat: usize,
    playing: bool,
    /// Posição de reprodução, em quadros da fonte. Fica negativa durante a contagem.
    pos: f64,
    /// Quadro em que o áudio dos stems começa a soar.
    audio_start: f64,
    /// Onde a reprodução retoma quando está parada.
    cursor: f64,
    next_beat: usize,
    /// Cliques da contagem inicial: (quadro da fonte, acentuado?).
    ci: Vec<(f64, bool)>,
    ci_idx: usize,
    click: Option<Click>,
    guide_on: bool,
    guide_gain: f32,
    /// Falas da contagem, do 1 ao 4.
    falas_ci: Vec<Arc<Vec<f32>>>,
    cues: Vec<Cue>,
    next_cue: usize,
    voice: Option<Voice>,
}

impl Renderer {
    pub fn new(rx: Receiver<Cmd>, shared: Arc<Shared>, out_rate: f64) -> Self {
        Renderer {
            rx,
            shared,
            out_rate,
            song: None,
            gains: Vec::new(),
            mutes: Vec::new(),
            solos: Vec::new(),
            master: 1.0,
            barras: Barras::default(),
            metro_on: false,
            metro_gain: 0.6,
            accent_on: false,
            first_beat: 0,
            playing: false,
            pos: 0.0,
            audio_start: 0.0,
            cursor: 0.0,
            next_beat: 0,
            ci: Vec::new(),
            ci_idx: 0,
            click: None,
            guide_on: true,
            guide_gain: 0.9,
            falas_ci: Vec::new(),
            cues: Vec::new(),
            next_cue: 0,
            voice: None,
        }
    }

    fn drain(&mut self) {
        while let Ok(cmd) = self.rx.try_recv() {
            self.apply(cmd);
        }
    }

    fn apply(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Unload => {
                self.playing = false;
                self.song = None;
                self.cues.clear();
                self.next_cue = 0;
                self.voice = None;
                self.click = None;
                self.cursor = 0.0;
                self.pos = 0.0;
                self.audio_start = 0.0;
                self.shared.duration.store(0f64.to_bits(), Ordering::Relaxed);
            }
            Cmd::Load(song) => {
                let n = song.tracks.len();
                self.shared
                    .duration
                    .store(song.duration_s().to_bits(), Ordering::Relaxed);
                self.first_beat = song.first_beat_idx;
                self.song = Some(song);
                self.gains = vec![1.0; n];
                self.mutes = vec![false; n];
                self.solos = vec![false; n];
                self.playing = false;
                self.cursor = 0.0;
                self.pos = 0.0;
                self.audio_start = 0.0;
                self.next_beat = 0;
                self.ci.clear();
                self.ci_idx = 0;
                self.click = None;
                self.cues.clear();
                self.next_cue = 0;
                self.voice = None;
            }
            Cmd::Cues(mut cues) => {
                cues.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
                self.cues = cues;
                let ref_pos = if self.playing { self.pos } else { self.cursor };
                self.next_cue = self
                    .cues
                    .partition_point(|c| c.time_s * SRC_RATE < ref_pos - 0.5);
            }
            Cmd::Contagem(falas) => self.falas_ci = falas,
            Cmd::Guide { on, gain } => {
                self.guide_on = on;
                self.guide_gain = gain.clamp(0.0, 1.5);
                if !on {
                    self.voice = None;
                }
            }
            Cmd::Play { count_in } => {
                let end = match &self.song {
                    Some(s) => s.frames as f64,
                    None => return,
                };
                let p = if self.cursor >= end - 1.0 { 0.0 } else { self.cursor };
                self.start_at(p, count_in);
                self.anunciar_parte(p);
                self.playing = true;
            }
            Cmd::Pause => {
                if self.playing {
                    self.cursor = self.pos.max(self.audio_start);
                    self.playing = false;
                    self.click = None;
                    self.voice = None;
                    self.ci.clear();
                    self.ci_idx = 0;
                }
            }
            Cmd::Seek(secs) => {
                if let Some(song) = &self.song {
                    let f = (secs * SRC_RATE).clamp(0.0, song.frames as f64);
                    self.cursor = f;
                    if self.playing {
                        self.start_at(f, 0);
                    }
                }
            }
            Cmd::Track { index, gain, mute, solo } => {
                if index < self.gains.len() {
                    self.gains[index] = gain.clamp(0.0, 2.0);
                    self.mutes[index] = mute;
                    self.solos[index] = solo;
                }
            }
            Cmd::Metronome { on, gain } => {
                self.metro_on = on;
                self.metro_gain = gain.clamp(0.0, 1.0);
            }
            Cmd::Master(gain) => self.master = gain.clamp(0.0, 1.5),
            Cmd::Accent(on) => self.accent_on = on,
            Cmd::FirstBeat(idx) => self.first_beat = idx,
        }
    }

    /// Prepara a reprodução a partir do quadro `p`, com contagem opcional.
    /// A contagem termina exatamente uma batida antes da próxima batida da grade.
    fn start_at(&mut self, p: f64, count_in: u32) {
        let song = match &self.song {
            Some(s) => Arc::clone(s),
            None => return,
        };
        self.audio_start = p;
        self.cursor = p;
        self.next_beat = song.beats.partition_point(|&b| b * SRC_RATE < p - 0.5);
        self.next_cue = self.cues.partition_point(|c| c.time_s * SRC_RATE < p - 0.5);
        self.voice = None;
        self.ci.clear();
        self.ci_idx = 0;
        self.click = None;
        self.pos = p;
        if count_in > 0 && song.bpm > 0.0 {
            let tf = SRC_RATE * 60.0 / song.bpm;
            let b_next = song
                .beats
                .get(self.next_beat)
                .map(|b| b * SRC_RATE)
                .unwrap_or(p);
            for k in (1..=count_in).rev() {
                self.ci.push((b_next - k as f64 * tf, k == count_in));
            }
            self.pos = self.ci[0].0.min(p);
        }
    }

    /// Play no começo de uma parte cuja voz já teria passado: fala o nome dela primeiro,
    /// depois vem a contagem (se houver) e só então a música.
    fn anunciar_parte(&mut self, p: f64) {
        const RESPIRO_S: f64 = 0.2;
        if !self.guide_on {
            return;
        }
        let folga = 0.05 * SRC_RATE;
        let passados = &self.cues[..self.next_cue.min(self.cues.len())];
        let Some(cue) = passados
            .iter()
            .filter(|c| c.parte_s * SRC_RATE >= p - folga)
            .min_by(|a, b| a.parte_s.total_cmp(&b.parte_s))
        else {
            return;
        };
        // sem o silêncio do fim do arquivo, para não atrasar a entrada à toa
        let fala = cue.clip.iter().rposition(|v| v.abs() > 0.01).map_or(0, |i| i / 2 + 1);
        self.pos -= fala as f64 + RESPIRO_S * SRC_RATE;
        self.voice = Some(Voice { clip: Arc::clone(&cue.clip), pos: 0.0 });
    }

    fn trigger_click(&mut self, accent: bool, forced: bool) {
        if !self.metro_on && !forced {
            return;
        }
        let freq = if accent && self.accent_on { 1500.0 } else { 1000.0 };
        let gain = if forced { self.metro_gain.max(0.5) } else { self.metro_gain };
        let total = (0.045 * self.out_rate) as u32;
        self.click = Some(Click {
            phase: 0.0,
            inc: (freq / self.out_rate) as f32,
            n: 0,
            total: total.max(1),
            amp: 0.5 * gain,
        });
    }

    fn publish(&self) {
        let (pos_s, counting) = if self.playing {
            (
                self.pos.max(self.audio_start) / SRC_RATE,
                self.pos < self.audio_start,
            )
        } else {
            (self.cursor / SRC_RATE, false)
        };
        self.shared.position.store(pos_s.to_bits(), Ordering::Relaxed);
        self.shared.playing.store(self.playing, Ordering::Relaxed);
        self.shared.counting.store(counting, Ordering::Relaxed);
    }

    /// Taxa da saída de som. Só muda ao abrir uma saída nova.
    pub fn definir_taxa(&mut self, taxa: f64) {
        self.out_rate = taxa;
    }

    #[cfg(test)]
    pub fn definir_barras(&mut self, barras: Barras) {
        self.barras = barras;
    }

    /// Tudo numa saída estéreo só.
    pub fn render(&mut self, out: &mut [f32]) {
        self.render_barras(out, 1);
    }

    /// Preenche `out` com o próximo trecho de áudio. Cada quadro tem `n` barras estéreo
    /// (L0, R0, L1, R1...), uma para cada destino de som.
    pub fn render_barras(&mut self, out: &mut [f32], n: usize) {
        self.drain();
        for s in out.iter_mut() {
            *s = 0.0;
        }
        if !self.playing {
            self.publish();
            return;
        }
        let song = match &self.song {
            Some(s) => Arc::clone(s),
            None => {
                self.playing = false;
                self.publish();
                return;
            }
        };
        let any_solo = self.solos.iter().any(|&s| s);
        let step = SRC_RATE / self.out_rate;
        let end = song.frames as f64;
        // posição do canal L da barra de cada som (a última barra serve de limite)
        let canal = |b: usize| b.min(n - 1) * 2;
        let (b_metro, b_guia) = (canal(self.barras.metronomo), canal(self.barras.guia));

        for frame in out.chunks_exact_mut(2 * n) {
            // cliques da contagem inicial
            while self.ci_idx < self.ci.len() && self.pos >= self.ci[self.ci_idx].0 {
                let accent = self.ci[self.ci_idx].1;
                self.ci_idx += 1;
                self.trigger_click(accent, true);
                // a voz conta junto com o clique e sempre termina no 4 (contagem de 2: "3, 4")
                let faltam = self.ci.len() - self.ci_idx;
                let n = self.falas_ci.len();
                if self.guide_on && n > 0 {
                    let clip = Arc::clone(&self.falas_ci[n - 1 - faltam % n]);
                    self.voice = Some(Voice { clip, pos: 0.0 });
                }
            }
            // cliques das batidas da música
            while self.next_beat < song.beats.len()
                && self.pos >= song.beats[self.next_beat] * SRC_RATE
            {
                let rel = self.next_beat as isize - self.first_beat as isize;
                let accent = rel.rem_euclid(COMPASSO) == 0;
                self.next_beat += 1;
                self.trigger_click(accent, false);
            }

            // avisos de voz
            while self.next_cue < self.cues.len()
                && self.pos >= self.cues[self.next_cue].time_s * SRC_RATE
            {
                let clip = Arc::clone(&self.cues[self.next_cue].clip);
                self.next_cue += 1;
                if self.guide_on {
                    self.voice = Some(Voice { clip, pos: 0.0 });
                }
            }

            if self.pos >= self.audio_start && self.pos >= 0.0 {
                if self.pos >= end - 1.0 {
                    self.playing = false;
                    self.cursor = end;
                    self.pos = end;
                    self.click = None;
                    break;
                }
                let i = self.pos as usize;
                let frac = (self.pos - i as f64) as f32;
                let j = 2 * i;
                for (k, t) in song.tracks.iter().enumerate() {
                    if self.mutes[k] || (any_solo && !self.solos[k]) {
                        continue;
                    }
                    let g = self.gains[k] * self.master * DE_I16;
                    let b = canal(self.barras.faixas.get(k).copied().unwrap_or(0));
                    let d = &t.data;
                    if j + 3 < d.len() {
                        frame[b] += g * (d[j] as f32 * (1.0 - frac) + d[j + 2] as f32 * frac);
                        frame[b + 1] += g * (d[j + 1] as f32 * (1.0 - frac) + d[j + 3] as f32 * frac);
                    } else if j + 1 < d.len() {
                        frame[b] += g * d[j] as f32;
                        frame[b + 1] += g * d[j + 1] as f32;
                    }
                }
            }

            let mut voz_fim = false;
            if let Some(v) = self.voice.as_mut() {
                let i = v.pos as usize;
                let j = 2 * i;
                if j + 3 < v.clip.len() {
                    let fr = (v.pos - i as f64) as f32;
                    frame[b_guia] += self.guide_gain * (v.clip[j] * (1.0 - fr) + v.clip[j + 2] * fr);
                    frame[b_guia + 1] += self.guide_gain * (v.clip[j + 1] * (1.0 - fr) + v.clip[j + 3] * fr);
                    v.pos += step;
                } else {
                    voz_fim = true;
                }
            }
            if voz_fim {
                self.voice = None;
            }

            let mut finished = false;
            if let Some(c) = self.click.as_mut() {
                let env = 1.0 - c.n as f32 / c.total as f32;
                let v = (c.phase * TAU).sin() * env * env * c.amp;
                frame[b_metro] += v;
                frame[b_metro + 1] += v;
                c.phase += c.inc;
                if c.phase >= 1.0 {
                    c.phase -= 1.0;
                }
                c.n += 1;
                finished = c.n >= c.total;
            }
            if finished {
                self.click = None;
            }

            for v in frame.iter_mut() {
                *v = v.clamp(-1.0, 1.0);
            }
            self.pos += step;
        }
        self.publish();
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::sync::mpsc::{channel, Sender};

    const R: usize = 44100;

    fn motor(out_rate: f64) -> (Renderer, Sender<Cmd>, Arc<Shared>) {
        let (tx, rx) = channel();
        let sh = Arc::new(Shared::new());
        (Renderer::new(rx, Arc::clone(&sh), out_rate), tx, sh)
    }

    fn i16s(v: &[f32]) -> Vec<i16> {
        v.iter().map(|x| (x * 32768.0).round() as i16).collect()
    }

    /// Faixa constante (l, r) com `quadros` quadros.
    fn faixa(_id: &str, quadros: usize, l: f32, r: f32) -> Track {
        Track { data: i16s(&[l, r]).repeat(quadros) }
    }

    #[test]
    fn unload_solta_a_memoria_e_para() {
        let (mut r, tx, sh) = motor(44100.0);
        let s = musica(vec![faixa("a", R, 0.2, 0.2)], vec![], 0.0, 0);
        let fraca = Arc::downgrade(&s);
        tx.send(Cmd::Load(s)).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        render(&mut r, 100);
        tx.send(Cmd::Unload).unwrap();
        assert!(render(&mut r, 100).iter().all(|&v| v == 0.0));
        assert!(fraca.upgrade().is_none() && !sh.playing());
        assert_eq!((sh.position_s(), sh.duration_s()), (0.0, 0.0));
    }

    #[test]
    fn trocar_a_taxa_no_meio_mantem_o_andamento() {
        let (mut r, tx, sh) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", 3 * R, 0.2, 0.2)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        render(&mut r, R);
        r.definir_taxa(48000.0);
        render(&mut r, 48000);
        assert!((sh.position_s() - 2.0).abs() < 1e-3, "{}", sh.position_s());
    }

    fn musica(tracks: Vec<Track>, beats: Vec<f64>, bpm: f64, first: usize) -> Arc<Song> {
        Arc::new(Song::new(tracks, beats, bpm, first))
    }

    /// Renderiza `quadros` quadros de uma vez e devolve o buffer estéreo.
    fn render(r: &mut Renderer, quadros: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; quadros * 2];
        r.render(&mut out);
        out
    }

    fn esq(buf: &[f32], quadro: usize) -> f32 {
        buf[2 * quadro]
    }

    /// Trocas de sinal do canal esquerdo em [ini, ini+n).
    fn cruzamentos(buf: &[f32], ini: usize, n: usize) -> usize {
        (ini..ini + n - 1)
            .filter(|&i| (esq(buf, i) >= 0.0) != (esq(buf, i + 1) >= 0.0))
            .count()
    }

    fn perto(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    // ------------------------------------------------------------ básico
    #[test]
    fn song_calcula_quadros_e_duracao_pela_maior_faixa() {
        let s = Song::new(vec![faixa("a", 100, 0.0, 0.0), faixa("b", R, 0.0, 0.0)], vec![], 0.0, 0);
        assert_eq!(s.frames, R);
        assert!((s.duration_s() - 1.0).abs() < 1e-9);
        assert_eq!(Song::new(vec![], vec![], 0.0, 0).frames, 0);
    }

    #[test]
    fn parado_gera_silencio() {
        let (mut r, tx, sh) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.5, 0.5)], vec![], 120.0, 0))).unwrap();
        let mut out = vec![1.0f32; 512];
        r.render(&mut out);
        assert!(out.iter().all(|&v| v == 0.0));
        assert!(!sh.playing());
        assert!((sh.duration_s() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn play_sem_musica_nao_faz_nada() {
        let (mut r, tx, sh) = motor(44100.0);
        tx.send(Cmd::Play { count_in: 4 }).unwrap();
        let out = render(&mut r, 256);
        assert!(out.iter().all(|&v| v == 0.0));
        assert!(!sh.playing());
    }

    // ------------------------------------------------------------ mixagem
    #[test]
    fn mistura_faixas_com_ganho() {
        let (mut r, tx, sh) = motor(44100.0);
        let s = musica(vec![faixa("a", R, 0.2, 0.1), faixa("b", R, 0.3, -0.3)], vec![], 0.0, 0);
        tx.send(Cmd::Load(s)).unwrap();
        tx.send(Cmd::Track { index: 1, gain: 2.0, mute: false, solo: false }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let out = render(&mut r, 64);
        assert!(sh.playing());
        assert!(perto(out[20], 0.2 + 0.6), "L = {}", out[20]);
        assert!(perto(out[21], 0.1 - 0.6), "R = {}", out[21]);
    }

    #[test]
    fn mute_tira_a_faixa() {
        let (mut r, tx, _) = motor(44100.0);
        let s = musica(vec![faixa("a", R, 0.2, 0.2), faixa("b", R, 0.3, 0.3)], vec![], 0.0, 0);
        tx.send(Cmd::Load(s)).unwrap();
        tx.send(Cmd::Track { index: 0, gain: 1.0, mute: true, solo: false }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        assert!(perto(render(&mut r, 16)[10], 0.3));
    }

    #[test]
    fn solo_isola_e_soma_so_as_faixas_em_solo() {
        let (mut r, tx, _) = motor(44100.0);
        let s = musica(
            vec![faixa("a", R, 0.1, 0.1), faixa("b", R, 0.2, 0.2), faixa("c", R, 0.4, 0.4)],
            vec![],
            0.0,
            0,
        );
        tx.send(Cmd::Load(s)).unwrap();
        tx.send(Cmd::Track { index: 0, gain: 1.0, mute: false, solo: true }).unwrap();
        tx.send(Cmd::Track { index: 2, gain: 1.0, mute: false, solo: true }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        assert!(perto(render(&mut r, 16)[10], 0.5));
        // mute vence solo
        tx.send(Cmd::Track { index: 2, gain: 1.0, mute: true, solo: true }).unwrap();
        assert!(perto(render(&mut r, 16)[10], 0.1));
    }

    #[test]
    fn ganho_e_saida_sao_limitados() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.3, -0.3)], vec![], 0.0, 0))).unwrap();
        // ganho 10 vira 2 -> 0.6
        tx.send(Cmd::Track { index: 0, gain: 10.0, mute: false, solo: false }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        assert!(perto(render(&mut r, 8)[4], 0.6));
        // duas faixas altas: a saída não passa de ±1
        tx.send(Cmd::Load(musica(
            vec![faixa("a", R, 0.9, -0.9), faixa("b", R, 0.9, -0.9)],
            vec![],
            0.0,
            0,
        )))
        .unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let out = render(&mut r, 8);
        assert_eq!((out[4], out[5]), (1.0, -1.0));
    }

    #[test]
    fn master_mexe_so_nas_faixas_e_preserva_cada_volume() {
        let (mut r, tx, _) = motor(44100.0);
        let s = musica(vec![faixa("a", R, 0.2, 0.2), faixa("b", R, 0.4, 0.4)], vec![], 0.0, 0);
        tx.send(Cmd::Load(s)).unwrap();
        tx.send(Cmd::Track { index: 1, gain: 0.5, mute: false, solo: false }).unwrap();
        tx.send(Cmd::Master(0.5)).unwrap();
        tx.send(Cmd::Guide { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Cues(vec![Cue { time_s: 0.01, parte_s: 0.0, clip: clip(R / 2, 0.3) }])).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let out = render(&mut r, 1000);
        assert!(perto(out[20], 0.1 + 0.1), "{}", out[20]);
        assert!(perto(out[1800], 0.2 + 0.3), "a voz não muda: {}", out[1800]);
        tx.send(Cmd::Master(1.0)).unwrap();
        tx.send(Cmd::Guide { on: false, gain: 1.0 }).unwrap();
        assert!(perto(render(&mut r, 16)[10], 0.2 + 0.2), "volta igual");
    }

    #[test]
    fn cada_som_vai_so_para_a_sua_barra() {
        let (mut r, tx, _) = motor(44100.0);
        let s = musica(vec![faixa("a", R, 0.2, 0.1), faixa("b", R, 0.4, 0.3)], vec![0.0], 120.0, 0);
        tx.send(Cmd::Load(s)).unwrap();
        tx.send(Cmd::Metronome { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Guide { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Cues(vec![Cue { time_s: 0.0, parte_s: 0.0, clip: clip(R, 0.5) }])).unwrap();
        r.definir_barras(Barras { faixas: vec![0, 3], metronomo: 1, guia: 2 });
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let mut out = vec![0.0; 1000 * 8];
        r.render_barras(&mut out, 4);
        for q in out.chunks(8) {
            assert!(perto(q[0], 0.2) && perto(q[1], 0.1), "música sem clique nem voz: {q:?}");
            assert!(perto(q[4], 0.5) && perto(q[6], 0.4) && perto(q[7], 0.3));
        }
        assert!(out.chunks(8).any(|q| q[2].abs() > 0.2), "o clique sai na barra dele");
    }

    #[test]
    fn indice_de_faixa_invalido_e_ignorado() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.3, 0.3)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Track { index: 7, gain: 0.0, mute: true, solo: true }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        assert!(perto(render(&mut r, 8)[4], 0.3));
    }

    #[test]
    fn load_reseta_mixer_e_para() {
        let (mut r, tx, sh) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.3, 0.3)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Track { index: 0, gain: 1.0, mute: true, solo: false }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        render(&mut r, 100);
        tx.send(Cmd::Load(musica(vec![faixa("b", 2 * R, 0.4, 0.4)], vec![], 0.0, 0))).unwrap();
        render(&mut r, 8);
        assert!(!sh.playing());
        assert_eq!(sh.position_s(), 0.0);
        assert!((sh.duration_s() - 2.0).abs() < 1e-9);
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        assert!(perto(render(&mut r, 8)[4], 0.4), "mute não pode sobrar da música anterior");
    }

    // ------------------------------------------------------- taxa de saída
    #[test]
    fn posicao_avanca_certo_com_saida_a_48k() {
        let (mut r, tx, sh) = motor(48000.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", 3 * R, 0.1, 0.1)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        render(&mut r, 48000);
        assert!((sh.position_s() - 1.0).abs() < 1e-3, "{}", sh.position_s());
    }

    #[test]
    fn interpola_entre_amostras() {
        // saída com o dobro da taxa: cada quadro intermediário é a média dos vizinhos
        let (mut r, tx, _) = motor(88200.0);
        let t = Track { data: i16s(&[0.0, 0.0, 1.0, -1.0, 0.0, 0.0, 0.0, 0.0]) };
        tx.send(Cmd::Load(musica(vec![t], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let out = render(&mut r, 4);
        assert!(perto(out[2], 0.5) && perto(out[3], -0.5), "{:?}", &out[..8]);
        assert!(perto(out[4], 1.0));
    }

    // ------------------------------------------------- pausa, seek, fim
    #[test]
    fn pausa_guarda_posicao_e_seek_move_cursor() {
        let (mut r, tx, sh) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", 2 * R, 0.1, 0.1)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        render(&mut r, R / 10);
        tx.send(Cmd::Pause).unwrap();
        let out = render(&mut r, 64);
        assert!(out.iter().all(|&v| v == 0.0));
        assert!(!sh.playing());
        assert!((sh.position_s() - 0.1).abs() < 1e-3);

        tx.send(Cmd::Seek(1.5)).unwrap();
        render(&mut r, 1);
        assert!((sh.position_s() - 1.5).abs() < 1e-9);
        tx.send(Cmd::Seek(99.0)).unwrap();
        render(&mut r, 1);
        assert!((sh.position_s() - 2.0).abs() < 1e-9, "seek além do fim vai para o fim");
        tx.send(Cmd::Seek(-3.0)).unwrap();
        render(&mut r, 1);
        assert_eq!(sh.position_s(), 0.0);
    }

    #[test]
    fn seek_tocando_continua_do_novo_ponto() {
        let (mut r, tx, sh) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", 3 * R, 0.1, 0.1)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        render(&mut r, 1000);
        tx.send(Cmd::Seek(2.0)).unwrap();
        render(&mut r, R / 2);
        assert!(sh.playing());
        assert!((sh.position_s() - 2.5).abs() < 1e-3);
    }

    #[test]
    fn fim_da_musica_para_e_play_recomeca_do_inicio() {
        let (mut r, tx, sh) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", 1000, 0.2, 0.2)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let out = render(&mut r, 2000);
        assert!(!sh.playing());
        assert!((sh.position_s() - 1000.0 / 44100.0).abs() < 1e-9);
        assert!(perto(esq(&out, 500), 0.2));
        assert!(out[2 * 1000..].iter().all(|&v| v == 0.0), "depois do fim só silêncio");

        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        render(&mut r, 100);
        assert!(sh.playing());
        assert!((sh.position_s() - 100.0 / 44100.0).abs() < 1e-6);
    }

    // ------------------------------------------------------------ metrônomo
    #[test]
    fn metronomo_clica_nas_batidas_com_acento_no_primeiro_tempo() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Accent(true)).unwrap();
        // batidas a cada 0,1 s; o "1" do compasso é a batida de índice 1 (0,2 s)
        let beats = vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.0, 0.0)], beats, 600.0, 1))).unwrap();
        tx.send(Cmd::Metronome { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let out = render(&mut r, R * 7 / 10);

        assert!((0..4410).all(|i| esq(&out, i) == 0.0), "nada antes da 1ª batida");
        let janela = 1900; // ~43 ms, dentro do clique de 45 ms
        let normal = cruzamentos(&out, 4410, janela); // 1000 Hz
        let acento = cruzamentos(&out, 8820, janela); // 1500 Hz
        let normal2 = cruzamentos(&out, 13230, janela);
        let acento2 = cruzamentos(&out, 26460, janela); // índice 5 = 1 + 4
        assert!((80..=95).contains(&normal), "normal: {normal}");
        assert!((125..=140).contains(&acento), "acento: {acento}");
        assert!((80..=95).contains(&normal2));
        assert!((125..=140).contains(&acento2));
        // o clique acaba antes da próxima batida
        assert!((4410 + 2000..8820).all(|i| esq(&out, i) == 0.0));
    }

    /// Cruzamentos por zero em 40 ms a partir de cada batida (agudo = mais cruzamentos).
    fn cliques(r: &mut Renderer, n: usize) -> Vec<usize> {
        let out = render(r, 4410 * n + 2000);
        (0..n).map(|k| cruzamentos(&out, 4410 * k + 1, 1500)).collect()
    }

    #[test]
    fn sem_acento_todos_os_cliques_sao_iguais() {
        let (mut r, tx, _) = motor(44100.0);
        let beats = (0..9).map(|k| k as f64 * 0.1).collect();
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.0, 0.0)], beats, 600.0, 1))).unwrap();
        tx.send(Cmd::Metronome { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let c = cliques(&mut r, 8);
        assert!(c.iter().all(|&v| v.abs_diff(c[0]) <= 1), "{c:?}");
    }

    #[test]
    fn first_beat_muda_o_acento_sem_recarregar() {
        let (mut r, tx, _) = motor(44100.0);
        let beats = (0..9).map(|k| k as f64 * 0.1).collect();
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.0, 0.0)], beats, 600.0, 1))).unwrap();
        tx.send(Cmd::Metronome { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Accent(true)).unwrap();
        tx.send(Cmd::FirstBeat(2)).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let c = cliques(&mut r, 8);
        let agudos: Vec<usize> = (0..8).filter(|&k| c[k] > c[0] + 10).collect();
        assert_eq!(agudos, vec![2, 6], "{c:?}");
    }

    #[test]
    fn metronomo_desligado_fica_mudo() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.0, 0.0)], vec![0.1, 0.2], 600.0, 0))).unwrap();
        tx.send(Cmd::Metronome { on: false, gain: 1.0 }).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        assert!(render(&mut r, R / 2).iter().all(|&v| v == 0.0));
    }

    #[test]
    fn contagem_inicial_toca_antes_do_audio_mesmo_com_metronomo_desligado() {
        let (mut r, tx, sh) = motor(44100.0);
        // 120 BPM (0,5 s por batida), primeira batida em 0,5 s
        let beats: Vec<f64> = (1..=8).map(|k| k as f64 * 0.5).collect();
        tx.send(Cmd::Load(musica(vec![faixa("a", 5 * R, 0.3, 0.3)], beats, 120.0, 0))).unwrap();
        tx.send(Cmd::Metronome { on: false, gain: 0.0 }).unwrap();
        tx.send(Cmd::Play { count_in: 4 }).unwrap();

        let out = render(&mut r, 100);
        assert!(sh.playing() && sh.counting());
        assert_eq!(sh.position_s(), 0.0, "durante a contagem a posição fica no ponto de partida");
        assert!(out.iter().any(|&v| v != 0.0), "1º clique da contagem logo no início");
        // termina a contagem: 4 cliques espaçados de 0,5 s; o último cai no início do áudio
        let resto = render(&mut r, 3 * R / 2 - 100 + R / 4);
        let idx = |q: usize| q - 100; // quadro absoluto -> índice em `resto`
        assert_eq!(esq(&resto, idx(R / 4)), 0.0, "silêncio entre cliques");
        assert!(esq(&resto, idx(R / 2)) != 0.0 || esq(&resto, idx(R / 2) + 5) != 0.0);
        assert!(perto(esq(&resto, idx(3 * R / 2 + 3000)), 0.3), "áudio entra após a contagem");
        assert!(!sh.counting());
        assert!((sh.position_s() - 0.25).abs() < 1e-3);
    }

    #[test]
    fn primeiro_clique_da_contagem_e_acentuado() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Accent(true)).unwrap();
        let beats: Vec<f64> = (1..=8).map(|k| k as f64 * 0.5).collect();
        tx.send(Cmd::Load(musica(vec![faixa("a", 5 * R, 0.0, 0.0)], beats, 120.0, 0))).unwrap();
        tx.send(Cmd::Play { count_in: 4 }).unwrap();
        let out = render(&mut r, R);
        let primeiro = cruzamentos(&out, 0, 1900);
        let segundo = cruzamentos(&out, R / 2, 1900);
        assert!(primeiro > segundo + 30, "{primeiro} vs {segundo}");
    }

    // ------------------------------------------------------------ vozes guia
    fn clip(quadros: usize, v: f32) -> Arc<Vec<f32>> {
        Arc::new(vec![v; quadros * 2])
    }

    #[test]
    fn aviso_de_voz_toca_no_tempo_certo() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.0, 0.0)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Guide { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Cues(vec![Cue { time_s: 0.05, parte_s: 0.0, clip: clip(200, 0.4) }])).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let out = render(&mut r, R / 10);
        let ini = (0.05 * 44100.0f64).ceil() as usize;
        assert_eq!(esq(&out, ini - 1), 0.0);
        assert!(perto(esq(&out, ini + 10), 0.4));
        assert_eq!(esq(&out, ini + 400), 0.0, "voz acabou");
    }

    /// (início e fim da voz, 1º clique, início da música) em quadros. Voz = 0,4; música = 0,1.
    fn anuncio(p: f64, contagem: u32, guia: bool) -> (Option<usize>, Option<usize>, usize) {
        let (mut r, tx, _) = motor(44100.0);
        let beats: Vec<f64> = (0..20).map(|k| k as f64 * 0.5).collect();
        tx.send(Cmd::Load(musica(vec![faixa("a", 10 * R, 0.1, 0.1)], beats, 120.0, 0))).unwrap();
        tx.send(Cmd::Guide { on: guia, gain: 1.0 }).unwrap();
        let mut voz = vec![0.4; R]; // 0,5 s de fala + 0,5 s de silêncio
        voz.resize(2 * R, 0.0);
        tx.send(Cmd::Cues(vec![
            Cue { time_s: -1.0, parte_s: 0.0, clip: Arc::new(voz.clone()) },
            Cue { time_s: 2.0, parte_s: 4.0, clip: Arc::new(voz) },
        ]))
        .unwrap();
        tx.send(Cmd::Seek(p)).unwrap();
        tx.send(Cmd::Play { count_in: contagem }).unwrap();
        let out = render(&mut r, 4 * R);
        let acha = |v: f32, ini: usize| (ini..4 * R).find(|&i| perto(esq(&out, i), v));
        let voz = acha(0.4, 0);
        let fim_voz = voz.map_or(0, |v| v + R / 2);
        let clique = (contagem > 0).then(|| (fim_voz..4 * R).find(|&i| esq(&out, i) != 0.0).unwrap());
        // a música é o primeiro trecho constante em 0,1
        let musica = (0..4 * R - 50).find(|&i| (i..i + 50).all(|k| perto(esq(&out, k), 0.1))).unwrap();
        (voz, clique, musica)
    }

    #[test]
    fn primeira_parte_e_anunciada_antes_da_contagem() {
        // voz 0,5 s + respiro 0,2 s, depois 4 cliques a cada 0,5 s e a música
        let (voz, clique, musica) = anuncio(0.0, 4, true);
        assert_eq!(voz, Some(0));
        assert!(clique.unwrap().abs_diff(R * 7 / 10) < 5, "{clique:?}");
        assert!(musica.abs_diff(R * 27 / 10) < 5, "{musica}");
    }

    #[test]
    fn primeira_parte_sem_contagem_e_play_no_meio() {
        let (voz, _, musica) = anuncio(0.0, 0, true);
        assert_eq!(voz, Some(0));
        assert!(musica.abs_diff(R * 7 / 10) < 5, "{musica}");
        // play direto no começo da 2ª parte: também anuncia
        assert_eq!(anuncio(4.0, 0, true).0, Some(0));
        // no meio de uma parte, ou com a guia desligada: entra direto
        assert_eq!((anuncio(5.0, 0, true).0, anuncio(5.0, 0, true).2), (None, 0));
        assert_eq!((anuncio(0.0, 0, false).0, anuncio(0.0, 0, false).2), (None, 0));
    }

    #[test]
    fn contagem_falada_acompanha_os_cliques() {
        // amostra logo depois do clique (45 ms) de cada batida da contagem; "n" vale n/10
        let contar = |contagem: u32, guia: bool| -> Vec<f32> {
            let (mut r, tx, _) = motor(44100.0);
            let beats: Vec<f64> = (0..4).map(|k| k as f64 * 0.5).collect();
            tx.send(Cmd::Load(musica(vec![faixa("a", 2 * R, 0.0, 0.0)], beats, 120.0, 0))).unwrap();
            tx.send(Cmd::Guide { on: guia, gain: 1.0 }).unwrap();
            tx.send(Cmd::Contagem((1..=4).map(|n| clip(R / 4, n as f32 / 10.0)).collect())).unwrap();
            tx.send(Cmd::Play { count_in: contagem }).unwrap();
            let out = render(&mut r, 3 * R);
            (0..=contagem as usize).map(|k| (esq(&out, k * R / 2 + R / 10) * 10.0).round()).collect()
        };
        assert_eq!(contar(4, true), [1.0, 2.0, 3.0, 4.0, 0.0]);
        assert_eq!(contar(2, true), [3.0, 4.0, 0.0]);
        assert_eq!(contar(4, false), [0.0; 5], "voz guia desligada: só cliques");
    }

    #[test]
    fn guia_desligada_nao_toca_voz() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.0, 0.0)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Guide { on: false, gain: 1.0 }).unwrap();
        tx.send(Cmd::Cues(vec![Cue { time_s: 0.01, parte_s: 0.0, clip: clip(200, 0.4) }])).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        assert!(render(&mut r, R / 10).iter().all(|&v| v == 0.0));
    }

    #[test]
    fn avisos_fora_de_ordem_e_antes_do_cursor() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.0, 0.0)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Guide { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Seek(0.5)).unwrap();
        tx.send(Cmd::Cues(vec![
            Cue { time_s: 0.6, parte_s: 0.0, clip: clip(100, 0.5) },
            Cue { time_s: 0.1, parte_s: 0.0, clip: clip(100_000, 0.2) }, // já passou: não pode tocar
        ]))
        .unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        let out = render(&mut r, R / 5); // 0,5 s .. 0,7 s
        assert!((0..4000).all(|i| esq(&out, i) == 0.0));
        assert!(perto(esq(&out, 4410 + 50), 0.5));
    }

    #[test]
    fn desligar_guia_corta_voz_tocando() {
        let (mut r, tx, _) = motor(44100.0);
        tx.send(Cmd::Load(musica(vec![faixa("a", R, 0.0, 0.0)], vec![], 0.0, 0))).unwrap();
        tx.send(Cmd::Guide { on: true, gain: 1.0 }).unwrap();
        tx.send(Cmd::Cues(vec![Cue { time_s: 0.0, parte_s: 0.0, clip: clip(R, 0.3) }])).unwrap();
        tx.send(Cmd::Play { count_in: 0 }).unwrap();
        assert!(perto(render(&mut r, 100)[100], 0.3));
        tx.send(Cmd::Guide { on: false, gain: 1.0 }).unwrap();
        assert!(render(&mut r, 100).iter().all(|&v| v == 0.0));
    }
}
