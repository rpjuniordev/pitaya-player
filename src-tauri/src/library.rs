//! Biblioteca do Player: lê os templates (pasta com template.json + stems/) e monta a música,
//! os avisos de voz e a lista de partes. Só leitura: quem edita é o Pitaya Editor.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::decode::decodificar;
use crate::mixer::{Cue, Song, Track, SRC_RATE};

fn um() -> f64 {
    1.0
}
fn quatro() -> u32 {
    4
}

#[derive(Deserialize, Serialize, Clone)]
pub struct Parte {
    pub nome: String,
    pub inicio_s: f64,
    pub fim_s: f64,
    #[serde(default = "um")]
    pub confianca: f64,
}

#[derive(Deserialize)]
struct FaixaArq {
    id: String,
    nome: String,
    arquivo: String,
}

#[derive(Deserialize)]
struct GuiaArq {
    #[serde(default = "quatro")]
    antecedencia_batidas: u32,
}

impl Default for GuiaArq {
    fn default() -> Self {
        GuiaArq { antecedencia_batidas: 4 }
    }
}

#[derive(Deserialize)]
struct TemplateArq {
    #[serde(default)]
    titulo: String,
    #[serde(default)]
    duracao_s: f64,
    #[serde(default)]
    bpm: f64,
    #[serde(default)]
    primeiro_tempo_idx: usize,
    #[serde(default)]
    batidas_s: Vec<f64>,
    #[serde(default)]
    partes: Vec<Parte>,
    #[serde(default)]
    faixas: Vec<FaixaArq>,
    #[serde(default)]
    guia: GuiaArq,
}

#[derive(Serialize)]
pub struct FaixaInfo {
    pub id: String,
    pub nome: String,
}

#[derive(Serialize)]
pub struct InfoMusica {
    pub pasta: String,
    pub titulo: String,
    pub duracao_s: f64,
    pub bpm: f64,
    pub antecedencia_batidas: u32,
    pub faixas: Vec<FaixaInfo>,
    pub partes: Vec<Parte>,
    pub avisos: Vec<String>,
    /// Envelope da música inteira (0 a 1) para desenhar a forma de onda.
    pub picos: Vec<f32>,
}

#[derive(Serialize)]
pub struct ItemBiblioteca {
    pub pasta: String,
    pub titulo: String,
    pub bpm: f64,
    pub duracao_s: f64,
}

pub struct Carregada {
    pub song: Song,
    pub info: InfoMusica,
    pub cues: Vec<Cue>,
    /// Falas "1, 2, 3, 4" da contagem; vazio se faltar alguma.
    pub contagem: Vec<Arc<Vec<f32>>>,
}

fn ler_template(pasta: &Path) -> Result<TemplateArq, String> {
    let caminho = pasta.join("template.json");
    let texto = std::fs::read_to_string(&caminho)
        .map_err(|e| format!("Não consegui ler {}: {e}", caminho.display()))?;
    serde_json::from_str(&texto)
        .map_err(|e| format!("template.json inválido em {}: {e}", pasta.display()))
}

/// Confere se `pasta` pode ser excluída: tem de ser uma música (ter template.json) e estar
/// diretamente dentro da biblioteca. Nunca aceita a própria biblioteca nem algo fora dela.
pub fn pasta_para_excluir(base: &Path, pasta: &Path) -> Result<PathBuf, String> {
    let real = |p: &Path| {
        p.canonicalize().map_err(|_| format!("Pasta não encontrada: {}", p.display()))
    };
    if real(pasta)?.parent() != Some(real(base)?.as_path()) {
        return Err("Essa pasta não está dentro da biblioteca.".into());
    }
    if !pasta.join("template.json").is_file() {
        return Err("Essa pasta não é uma música do Pitaya (falta o template.json).".into());
    }
    Ok(pasta.to_path_buf())
}

/// Nome de pasta a partir do título: igual ao do Pitaya Editor.
pub fn slug(texto: &str) -> String {
    let mut s = String::new();
    for c in texto.to_lowercase().chars() {
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            x if x.is_ascii() => x,
            _ => continue,
        };
        s.push(if c.is_ascii_alphanumeric() { c } else { '-' });
    }
    let mut out = String::new();
    for c in s.chars() {
        if c == '-' && (out.is_empty() || out.ends_with('-')) {
            continue;
        }
        out.push(c);
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "musica".into() } else { out }
}

// ------------------------------------------------------------------ vozes
/// "Pré-refrão 2" -> "pre-refrao": nome do arquivo de voz que cobre esta parte.
pub fn chave_clip(nome: &str) -> String {
    let mut s = String::new();
    for c in nome.trim().to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'â' | 'ã' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' | 'ü' => 'u',
            'ç' => 'c',
            x => x,
        };
        s.push(c);
    }
    let s = s.trim_end_matches(|c: char| c.is_ascii_digit() || c.is_whitespace());
    s.split_whitespace().collect::<Vec<_>>().join("-")
}

fn reamostrar_estereo(dados: &[f32], de: u32) -> Vec<f32> {
    if de as f64 == SRC_RATE {
        return dados.to_vec();
    }
    let quadros = dados.len() / 2;
    let razao = de as f64 / SRC_RATE;
    let saida_quadros = (quadros as f64 / razao) as usize;
    let mut out = Vec::with_capacity(saida_quadros * 2);
    for k in 0..saida_quadros {
        let src = k as f64 * razao;
        let i = src as usize;
        let fr = (src - i as f64) as f32;
        let i1 = (i + 1).min(quadros - 1);
        for c in 0..2 {
            out.push(dados[2 * i + c] * (1.0 - fr) + dados[2 * i1 + c] * fr);
        }
    }
    out
}

type Vozes = HashMap<String, Arc<Vec<f32>>>;

/// Deixa todas as vozes no mesmo volume percebido: nível médio da fala em -16 dB,
/// sem o pico passar de 0,9. Só pelo pico, falas curtas como "um" saltavam das outras.
fn nivelar_voz(dados: &mut [f32]) {
    const NIVEL: f32 = 0.158;
    let pico = dados.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    if pico <= 1e-4 {
        return;
    }
    // o silêncio entre as sílabas e no fim não conta
    let (soma, n) = dados
        .iter()
        .filter(|v| v.abs() > 0.011 * pico)
        .fold((0.0f64, 0u32), |(s, n), v| (s + (*v as f64).powi(2), n + 1));
    let medio = (soma / n.max(1) as f64).sqrt() as f32;
    let g = (0.9 / pico).min(NIVEL / medio);
    dados.iter_mut().for_each(|v| *v *= g);
}

fn carregar_vozes(dir: &Path, mapa: &mut Vozes) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let Some(chave) = p.file_stem().and_then(|x| x.to_str()).map(chave_clip) else { continue };
        // uma voz estragada não impede a música de tocar
        let Ok((dados, taxa)) = decodificar::<f32>(&p) else { continue };
        let mut dados = reamostrar_estereo(&dados, taxa);
        nivelar_voz(&mut dados);
        mapa.insert(chave, Arc::new(dados));
    }
}

/// Vozes da música: as do app vencem, como no Editor (um .pitaya antigo traz a voz antiga);
/// as do .pitaya completam o que faltar.
fn vozes_da_musica(pasta: &Path, vozes_do_app: &Path) -> Vozes {
    let mut mapa = HashMap::new();
    carregar_vozes(&pasta.join("vozes"), &mut mapa);
    carregar_vozes(vozes_do_app, &mut mapa);
    mapa
}

/// um.wav, dois.wav, tres.wav e quatro.wav (só números no nome não serviriam: ver `chave_clip`).
fn falas_contagem(clips: &Vozes) -> Vec<Arc<Vec<f32>>> {
    ["um", "dois", "tres", "quatro"]
        .iter()
        .map(|n| clips.get(*n).cloned())
        .collect::<Option<_>>()
        .unwrap_or_default()
}

/// Um aviso de voz por parte, começando `antecedencia` batidas antes da entrada da parte.
fn montar_cues(partes: &[Parte], batidas: &[f64], antecedencia: u32, clips: &Vozes) -> Vec<Cue> {
    let mut cues = Vec::new();
    for p in partes {
        let Some(clip) = clips.get(&chave_clip(&p.nome)) else { continue };
        let idx = batidas.partition_point(|&b| b < p.inicio_s - 0.02);
        if idx < batidas.len() {
            cues.push(Cue {
                // sem batidas suficientes antes (Intro em 0:00): o motor fala antes da contagem
                time_s: idx.checked_sub(antecedencia as usize).map_or(-1.0, |i| batidas[i]),
                parte_s: p.inicio_s,
                clip: Arc::clone(clip),
            });
        }
    }
    cues
}

/// Resume a mixagem em `n` picos (0 a 1), para a forma de onda da linha do tempo.
fn calcular_picos(song: &Song, n: usize) -> Vec<f32> {
    if song.frames == 0 || n == 0 {
        return Vec::new();
    }
    let mut picos = vec![0i32; n];
    for i in 0..song.frames {
        let mut v = 0i32;
        for t in &song.tracks {
            if let Some(q) = t.data.get(2 * i..2 * i + 2) {
                v += q[0] as i32 + q[1] as i32;
            }
        }
        let b = ((i as u64 * n as u64) / song.frames as u64) as usize;
        picos[b] = picos[b].max(v.abs());
    }
    let max = picos.iter().copied().max().unwrap_or(0).max(1) as f32;
    picos.iter().map(|&p| p as f32 / max).collect()
}

// --------------------------------------------------------------- carregar
/// Decodifica os stems (um por thread) e devolve a música pronta para o motor.
pub fn carregar(pasta: &Path, vozes_do_app: &Path) -> Result<Carregada, String> {
    let t = ler_template(pasta)?;
    if t.faixas.is_empty() {
        return Err("Esta música não tem faixas.".into());
    }
    let tracks = std::thread::scope(|s| {
        let tarefas: Vec<_> = t
            .faixas
            .iter()
            .map(|f| {
                s.spawn(move || {
                    let (data, taxa) = decodificar::<i16>(&pasta.join(&f.arquivo))?;
                    if taxa as f64 != SRC_RATE {
                        return Err(format!(
                            "A faixa {} está a {taxa} Hz; o Pitaya espera {SRC_RATE} Hz.",
                            f.nome
                        ));
                    }
                    Ok(Track { data })
                })
            })
            .collect();
        tarefas
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err("Falha ao abrir uma das faixas.".into())))
            .collect::<Result<Vec<_>, String>>()
    })?;
    let song = Song::new(tracks, t.batidas_s.clone(), t.bpm, t.primeiro_tempo_idx);
    let titulo = if t.titulo.is_empty() {
        pasta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        t.titulo.clone()
    };
    let clips = vozes_da_musica(pasta, vozes_do_app);
    let mut avisos = Vec::new();
    if clips.is_empty() {
        avisos.push("não encontrei as vozes guia.".to_string());
    }
    let cues = montar_cues(&t.partes, &t.batidas_s, t.guia.antecedencia_batidas, &clips);
    let contagem = falas_contagem(&clips);
    let info = InfoMusica {
        pasta: pasta.to_string_lossy().into_owned(),
        titulo,
        duracao_s: if t.duracao_s > 0.0 { t.duracao_s } else { song.duration_s() },
        bpm: t.bpm,
        antecedencia_batidas: t.guia.antecedencia_batidas,
        faixas: t.faixas.iter().map(|f| FaixaInfo { id: f.id.clone(), nome: f.nome.clone() }).collect(),
        picos: calcular_picos(&song, 800),
        partes: t.partes,
        avisos,
    };
    Ok(Carregada { song, info, cues, contagem })
}

/// Lista as músicas da biblioteca: cada subpasta que tem um template.json.
pub fn listar(base: &Path) -> Result<Vec<ItemBiblioteca>, String> {
    let entradas =
        std::fs::read_dir(base).map_err(|e| format!("Não consegui abrir a biblioteca: {e}"))?;
    let mut itens = Vec::new();
    for e in entradas.flatten() {
        let p = e.path();
        // ponto na frente = importação de .pitaya que não terminou
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if let Ok(t) = ler_template(&p) {
            let titulo = if t.titulo.is_empty() {
                e.file_name().to_string_lossy().into_owned()
            } else {
                t.titulo
            };
            itens.push(ItemBiblioteca {
                pasta: p.to_string_lossy().into_owned(),
                titulo,
                bpm: t.bpm,
                duracao_s: t.duracao_s,
            });
        }
    }
    itens.sort_by_key(|i| slug(&i.titulo));
    Ok(itens)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::decode::teste_util::{escrever_wav, PastaTemp};
    use serde_json::json;

    /// Cria <raiz>/biblioteca/<nome> com duas faixas de 2 s e duas partes.
    fn criar(raiz: &Path, nome: &str, taxa: u32) -> PathBuf {
        let p = raiz.join("biblioteca").join(nome);
        std::fs::create_dir_all(&p).unwrap();
        let batidas: Vec<f64> = (0..8).map(|k| k as f64 * 0.25).collect();
        let tpl = json!({
            "titulo": nome, "bpm": 240.0, "primeiro_tempo_idx": 1, "batidas_s": batidas,
            "partes": [
                {"nome": "Intro", "inicio_s": 0.0, "fim_s": 1.0},
                {"nome": "Refrão 1", "inicio_s": 1.0, "fim_s": 2.0}
            ],
            "faixas": [
                {"id": "drums", "nome": "Bateria", "arquivo": "stems/drums.wav"},
                {"id": "bass", "nome": "Baixo", "arquivo": "stems/bass.wav"}
            ],
            "guia": {"antecedencia_batidas": 2}
        });
        std::fs::write(p.join("template.json"), tpl.to_string()).unwrap();
        escrever_wav(&p.join("stems/drums.wav"), 2, taxa, &vec![0.5; taxa as usize * 4]);
        escrever_wav(&p.join("stems/bass.wav"), 2, taxa, &vec![0.1; taxa as usize * 4]);
        p
    }

    #[test]
    fn carregar_monta_musica_vozes_e_avisos() {
        let r = PastaTemp::nova("player-carregar");
        let p = criar(r.path(), "Teste", 44100);
        let app = r.path().join("vozes");
        escrever_wav(&app.join("intro.wav"), 1, 44100, &[0.5; 100]);
        escrever_wav(&app.join("refrao.wav"), 1, 44100, &[0.5; 100]);
        escrever_wav(&p.join("vozes/refrao.wav"), 1, 44100, &[0.5; 30]);
        let c = carregar(&p, &app).unwrap();
        assert_eq!((c.song.tracks.len(), c.song.frames), (2, 88200));
        assert_eq!((c.info.faixas[0].nome.as_str(), c.info.faixas[1].nome.as_str()), ("Bateria", "Baixo"));
        assert!((c.info.duracao_s - 2.0).abs() < 1e-9);
        assert_eq!(c.info.picos.len(), 800);
        assert!(c.info.picos.iter().all(|&v| v > 0.99));
        assert!(c.info.avisos.is_empty());
        assert_eq!(c.cues.len(), 2);
        assert!(c.cues[0].time_s < 0.0, "a primeira parte é falada antes da contagem");
        assert!((c.cues[1].time_s - 0.5).abs() < 1e-9);
        assert_eq!(c.cues[1].clip.len(), 200, "a voz do app vence a do .pitaya");
        assert!((c.cues[1].clip[0] - 0.158).abs() < 1e-3, "nível médio em 0,158");
        assert!(c.contagem.is_empty());
        for n in ["um", "dois", "tres", "quatro"] {
            escrever_wav(&app.join(format!("{n}.wav")), 1, 44100, &[0.5; 10]);
        }
        assert_eq!(carregar(&p, &app).unwrap().contagem.len(), 4);
    }

    #[test]
    fn carregar_erros_claros() {
        let r = PastaTemp::nova("player-erros");
        let e = carregar(&criar(r.path(), "a", 48000), r.path()).err().unwrap();
        assert!(e.contains("48000") && e.contains("Bateria"), "{e}");
        let falta = criar(r.path(), "b", 44100);
        std::fs::remove_file(falta.join("stems/bass.wav")).unwrap();
        assert!(carregar(&falta, r.path()).err().unwrap().contains("Não consegui abrir"));
        assert!(carregar(&r.path().join("nada"), r.path()).is_err());
    }

    #[test]
    fn listar_ordena_sem_acento_e_ignora_o_resto() {
        let r = PastaTemp::nova("player-listar");
        for n in ["samuel", "Águas", "Bela", ".importando-1"] {
            criar(r.path(), n, 44100);
        }
        let base = r.path().join("biblioteca");
        std::fs::create_dir_all(base.join("vazia")).unwrap();
        let t: Vec<_> = listar(&base).unwrap().into_iter().map(|i| i.titulo).collect();
        assert_eq!(t, ["Águas", "Bela", "samuel"]);
    }

    #[test]
    fn excluir_so_aceita_musica_direto_na_biblioteca() {
        let r = PastaTemp::nova("player-excluir");
        let m = criar(r.path(), "a", 44100);
        let base = r.path().join("biblioteca");
        assert_eq!(pasta_para_excluir(&base, &m).unwrap(), m);
        for p in [base.clone(), m.join("stems"), r.path().to_path_buf(), base.join("nada")] {
            assert!(pasta_para_excluir(&base, &p).is_err());
        }
    }

    #[test]
    fn nomes_de_voz_e_de_pasta() {
        assert_eq!(chave_clip("Pré-refrão 2"), "pre-refrao");
        assert_eq!(slug("  Refrão: Ao Vivo!  "), "refrao-ao-vivo");
        assert_eq!(slug("???"), "musica");
    }

    #[test]
    fn reamostrar_de_22k_dobra_e_interpola() {
        let out = reamostrar_estereo(&[0.0, 0.0, 1.0, -1.0, 0.0, 0.0], 22050);
        assert_eq!(out.len(), 12);
        assert!((out[2] - 0.5).abs() < 1e-6 && (out[3] + 0.5).abs() < 1e-6);
    }
}
