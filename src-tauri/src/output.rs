//! Saída de som do Player: Oboe no Android, cpal no Windows (só para testar a tela no PC).
//!
//! Uma thread própria cuida da saída: abre quando chega um comando, fecha depois de alguns
//! segundos parada (para não gastar bateria) e, se o aparelho de som sumir (fone desconectado),
//! pausa a música. O `Renderer` sobrevive a essas trocas, então a posição nunca se perde.

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::mixer::{Cmd, Renderer, Shared};

/// Segundos parado até fechar a saída de som.
const OCIOSO_S: u32 = 10;

type Motor = Arc<Mutex<Renderer>>;

enum Aviso {
    /// Chegou comando: a saída precisa estar aberta.
    Acordar,
    /// A saída de número N parou (fone desconectado, por exemplo).
    Caiu(u64),
}

pub struct Engine {
    tx: Sender<Cmd>,
    avisos: Sender<Aviso>,
    pub shared: Arc<Shared>,
}

impl Engine {
    pub fn start() -> Result<Engine, String> {
        let (tx, rx) = channel::<Cmd>();
        let (avisos, recebe) = channel::<Aviso>();
        let shared = Arc::new(Shared::new());
        let motor = Arc::new(Mutex::new(Renderer::new(rx, Arc::clone(&shared), 48000.0)));
        let (sh, tx2, av2) = (Arc::clone(&shared), tx.clone(), avisos.clone());
        std::thread::Builder::new()
            .name("pitaya-audio".into())
            .spawn(move || cuidar(recebe, av2, tx2, motor, sh))
            .map_err(|e| format!("Não consegui iniciar a thread de áudio: {e}"))?;
        Ok(Engine { tx, avisos, shared })
    }

    pub fn send(&self, cmd: Cmd) -> Result<(), String> {
        let parou = "O motor de áudio parou.";
        self.tx.send(cmd).map_err(|_| parou.to_string())?;
        self.avisos.send(Aviso::Acordar).map_err(|_| parou.to_string())
    }
}

fn cuidar(recebe: Receiver<Aviso>, avisos: Sender<Aviso>, tx: Sender<Cmd>, motor: Motor, shared: Arc<Shared>) {
    let mut saida: Option<saida::Aberta> = None;
    let mut numero = 0u64;
    let mut parado = 0u32;
    loop {
        match recebe.recv_timeout(Duration::from_secs(1)) {
            Ok(Aviso::Acordar) => {
                parado = 0;
                if saida.is_none() {
                    numero += 1;
                    let (n, av) = (numero, avisos.clone());
                    let caiu = move || {
                        let _ = av.send(Aviso::Caiu(n));
                    };
                    match saida::abrir(Arc::clone(&motor), caiu) {
                        Ok(s) => {
                            shared.definir_erro(None);
                            saida = Some(s);
                        }
                        Err(e) => shared.definir_erro(Some(e)),
                    }
                }
            }
            Ok(Aviso::Caiu(n)) => {
                if n == numero && saida.take().is_some() {
                    // como os outros players: tirar o fone pausa, em vez de tocar no alto-falante.
                    // O Acordar reabre a saída nova, que recebe o Pause.
                    let _ = tx.send(Cmd::Pause);
                    let _ = avisos.send(Aviso::Acordar);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                parado = if shared.playing() { 0 } else { parado.saturating_add(1) };
                if parado >= OCIOSO_S {
                    saida = None;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(target_os = "android")]
mod saida {
    use super::Motor;
    use oboe::{
        AudioOutputCallback, AudioOutputStreamSafe, AudioStream, AudioStreamAsync, AudioStreamBase,
        AudioStreamBuilder, ContentType, DataCallbackResult, Error, Output, PerformanceMode,
        SharingMode, Stereo, Usage,
    };

    pub struct Aberta {
        stream: AudioStreamAsync<Output, Tocador>,
    }

    impl Drop for Aberta {
        fn drop(&mut self) {
            let _ = self.stream.stop();
        }
    }

    pub struct Tocador {
        motor: Motor,
        bloco: Vec<f32>,
        caiu: Box<dyn Fn() + Send>,
    }

    impl AudioOutputCallback for Tocador {
        type FrameType = (f32, Stereo);

        fn on_audio_ready(
            &mut self,
            _s: &mut dyn AudioOutputStreamSafe,
            quadros: &mut [(f32, f32)],
        ) -> DataCallbackResult {
            self.bloco.resize(quadros.len() * 2, 0.0);
            // só uma saída existe por vez: a trava só falha na troca, e aí sai silêncio
            match self.motor.try_lock() {
                Ok(mut m) => m.render(&mut self.bloco),
                Err(_) => self.bloco.fill(0.0),
            }
            for (q, b) in quadros.iter_mut().zip(self.bloco.chunks_exact(2)) {
                *q = (b[0], b[1]);
            }
            DataCallbackResult::Continue
        }

        fn on_error_after_close(&mut self, _s: &mut dyn AudioOutputStreamSafe, _e: Error) {
            (self.caiu)();
        }
    }

    pub fn abrir(motor: Motor, caiu: impl Fn() + Send + 'static) -> Result<Aberta, String> {
        let erro = |e: Error| format!("Não consegui abrir a saída de som: {e:?}");
        let tocador =
            Tocador { motor: motor.clone(), bloco: Vec::with_capacity(16384), caiu: Box::new(caiu) };
        // sem "baixa latência" de propósito: o buffer maior evita falhas no som
        let mut stream = AudioStreamBuilder::default()
            .set_performance_mode(PerformanceMode::None)
            .set_sharing_mode(SharingMode::Shared)
            .set_usage(Usage::Media)
            .set_content_type(ContentType::Music)
            .set_format::<f32>()
            .set_channel_count::<Stereo>()
            .set_callback(tocador)
            .open_stream()
            .map_err(erro)?;
        let taxa = stream.get_sample_rate();
        if let Ok(mut m) = motor.lock() {
            m.definir_taxa(taxa as f64);
        }
        stream.start().map_err(erro)?;
        Ok(Aberta { stream })
    }
}

#[cfg(not(target_os = "android"))]
mod saida {
    use super::Motor;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    pub struct Aberta {
        _stream: cpal::Stream,
    }

    pub fn abrir(motor: Motor, caiu: impl Fn() + Send + 'static) -> Result<Aberta, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("Nenhuma saída de áudio encontrada.")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        if config.sample_format() != cpal::SampleFormat::F32 {
            return Err(format!("Formato de áudio não suportado: {:?}", config.sample_format()));
        }
        let canais = config.channels() as usize;
        motor.lock().map_err(|e| e.to_string())?.definir_taxa(config.sample_rate().0 as f64);
        let mut bloco: Vec<f32> = Vec::new();
        let stream = device
            .build_output_stream(
                &config.config(),
                move |dados: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    bloco.resize(dados.len() / canais * 2, 0.0);
                    if let Ok(mut m) = motor.try_lock() {
                        m.render(&mut bloco);
                    }
                    dados.fill(0.0);
                    for (d, b) in dados.chunks_exact_mut(canais).zip(bloco.chunks_exact(2)) {
                        let n = canais.min(2);
                        d[..n].copy_from_slice(&b[..n]);
                    }
                },
                move |_| caiu(),
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Aberta { _stream: stream })
    }
}
