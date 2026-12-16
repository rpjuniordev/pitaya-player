//! Decodifica um arquivo de áudio (FLAC, MP3, WAV, OGG) para estéreo intercalado.

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::conv::ConvertibleSample;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Retorna (amostras estéreo intercaladas, taxa de amostragem). `S` é i16 (faixas) ou f32 (vozes).
pub fn decodificar<S: ConvertibleSample>(caminho: &Path) -> Result<(Vec<S>, u32), String> {
    let nome = caminho.display();
    let arquivo = File::open(caminho).map_err(|e| format!("Não consegui abrir {nome}: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(arquivo), Default::default());

    let mut dica = Hint::new();
    if let Some(ext) = caminho.extension().and_then(|e| e.to_str()) {
        dica.with_extension(ext);
    }
    let sonda = symphonia::default::get_probe()
        .format(&dica, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| format!("Formato de áudio não reconhecido em {nome}: {e}"))?;
    let mut formato = sonda.format;

    let faixa = formato
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| format!("Nenhuma faixa de áudio em {nome}"))?;
    let faixa_id = faixa.id;
    let taxa = faixa
        .codec_params
        .sample_rate
        .ok_or_else(|| format!("Taxa de amostragem desconhecida em {nome}"))?;
    let mut decodificador = symphonia::default::get_codecs()
        .make(&faixa.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Não consegui decodificar {nome}: {e}"))?;

    // reserva o tamanho certo: crescer aos poucos chegaria a ocupar o dobro da memória.
    // O limite (20 min) protege de um arquivo que minta o tamanho.
    let quadros = faixa.codec_params.n_frames.unwrap_or(0).min(taxa as u64 * 1200) as usize;
    let mut saida: Vec<S> = Vec::with_capacity(quadros * 2);
    loop {
        let pacote = match formato.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(format!("Erro lendo {nome}: {e}")),
        };
        if pacote.track_id() != faixa_id {
            continue;
        }
        match decodificador.decode(&pacote) {
            Ok(buf) => {
                let spec = *buf.spec();
                let canais = spec.channels.count();
                let mut amostras = SampleBuffer::<S>::new(buf.capacity() as u64, spec);
                amostras.copy_interleaved_ref(buf);
                for quadro in amostras.samples().chunks_exact(canais) {
                    match canais {
                        1 => {
                            saida.push(quadro[0]);
                            saida.push(quadro[0]);
                        }
                        _ => {
                            saida.push(quadro[0]);
                            saida.push(quadro[1]);
                        }
                    }
                }
            }
            Err(SymError::DecodeError(_)) => continue, // pacote corrompido: pula
            Err(e) => return Err(format!("Erro decodificando {nome}: {e}")),
        }
    }
    if saida.is_empty() {
        return Err(format!("O arquivo {nome} não tem áudio."));
    }
    Ok((saida, taxa))
}

/// Utilitários só para testes: gera arquivos WAV pequenos sem depender de nada.
#[cfg(test)]
pub(crate) mod teste_util {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Pasta temporária nova e vazia (apagada pelo `Drop`).
    pub struct PastaTemp(pub PathBuf);

    impl PastaTemp {
        pub fn nova(rotulo: &str) -> PastaTemp {
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "pitaya-teste-{rotulo}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            PastaTemp(p)
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for PastaTemp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Grava WAV PCM 16 bits. `amostras` já intercaladas, em -1..1.
    pub fn escrever_wav(caminho: &Path, canais: u16, taxa: u32, amostras: &[f32]) {
        let dados: Vec<u8> = amostras
            .iter()
            .flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
            .collect();
        let mut b = Vec::with_capacity(44 + dados.len());
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + dados.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&canais.to_le_bytes());
        b.extend_from_slice(&taxa.to_le_bytes());
        b.extend_from_slice(&(taxa * canais as u32 * 2).to_le_bytes());
        b.extend_from_slice(&(canais * 2).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(dados.len() as u32).to_le_bytes());
        b.extend_from_slice(&dados);
        if let Some(pai) = caminho.parent() {
            std::fs::create_dir_all(pai).unwrap();
        }
        std::fs::write(caminho, b).unwrap();
    }
}

#[cfg(test)]
mod testes {
    use super::teste_util::{escrever_wav, PastaTemp};
    use super::*;

    const TOL: f32 = 1.0 / 16384.0; // erro de quantização de 16 bits, com folga

    #[test]
    fn wav_estereo_preserva_amostras_e_taxa() {
        let dir = PastaTemp::nova("dec-est");
        let p = dir.path().join("a.wav");
        let orig: Vec<f32> = (0..2000).map(|i| ((i as f32) * 0.01).sin() * 0.8).collect();
        escrever_wav(&p, 2, 44100, &orig);
        let (dados, taxa) = decodificar::<f32>(&p).unwrap();
        assert_eq!(taxa, 44100);
        assert_eq!(dados.len(), orig.len());
        for (a, b) in dados.iter().zip(&orig) {
            assert!((a - b).abs() < TOL, "{a} != {b}");
        }
        let (d16, _) = decodificar::<i16>(&p).unwrap();
        for (a, b) in d16.iter().zip(&orig) {
            assert!((*a as f32 / 32768.0 - b).abs() < TOL, "{a} != {b}");
        }
    }

    #[test]
    fn wav_mono_vira_estereo_duplicado() {
        let dir = PastaTemp::nova("dec-mono");
        let p = dir.path().join("m.wav");
        let orig = [0.0, 0.25, -0.5, 0.75];
        escrever_wav(&p, 1, 48000, &orig);
        let (dados, taxa) = decodificar::<f32>(&p).unwrap();
        assert_eq!(taxa, 48000);
        assert_eq!(dados.len(), 8);
        for (i, v) in orig.iter().enumerate() {
            assert!((dados[2 * i] - v).abs() < TOL);
            assert_eq!(dados[2 * i], dados[2 * i + 1]);
        }
    }

    #[test]
    fn mais_de_dois_canais_usa_os_dois_primeiros() {
        let dir = PastaTemp::nova("dec-4ch");
        let p = dir.path().join("q.wav");
        escrever_wav(&p, 4, 44100, &[0.1, 0.2, 0.9, 0.9, 0.3, 0.4, 0.9, 0.9]);
        let (dados, _) = decodificar::<f32>(&p).unwrap();
        assert_eq!(dados.len(), 4);
        for (a, b) in dados.iter().zip([0.1, 0.2, 0.3, 0.4]) {
            assert!((a - b).abs() < TOL);
        }
    }

    #[test]
    fn arquivo_inexistente_da_erro_em_portugues() {
        let e = decodificar::<i16>(Path::new("/nao/existe/pitaya.flac")).unwrap_err();
        assert!(e.starts_with("Não consegui abrir"), "{e}");
    }

    #[test]
    fn arquivo_que_nao_e_audio_da_erro() {
        let dir = PastaTemp::nova("dec-lixo");
        let p = dir.path().join("lixo.flac");
        std::fs::write(&p, b"isto nao e audio nenhum, so texto").unwrap();
        assert!(decodificar::<i16>(&p).is_err());
    }

    #[test]
    fn wav_sem_amostras_da_erro() {
        let dir = PastaTemp::nova("dec-vazio");
        let p = dir.path().join("vazio.wav");
        escrever_wav(&p, 2, 44100, &[]);
        assert!(decodificar::<i16>(&p).is_err());
    }
}
