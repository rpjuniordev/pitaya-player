//! Arquivo .pitaya: uma música inteira (template + stems + vozes guia) num arquivo só.
//!
//! Por dentro é um ZIP comum:
//!   pitaya.json      identificação do formato e versão (sempre a primeira entrada)
//!   template.json    BPM, batidas, tempo 1, partes, faixas
//!   stems/<arquivo>  faixas de áudio (guardadas sem recomprimir: FLAC já é comprimido)
//!   vozes/<arquivo>  vozes guia, para o aviso falar também onde não há vozes instaladas
//!
//! O arquivo pode vir de outra pessoa, então a leitura só aceita esses nomes, sem subpastas.
//! Cópia do módulo do Pitaya Editor. O Player só importa; a parte de gravar fica para os testes.
//! Se o formato mudar no Editor, atualize aqui também.

#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
#[cfg(test)]
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use zip::write::SimpleFileOptions;
use zip::ZipArchive;
#[cfg(test)]
use zip::{CompressionMethod, ZipWriter};

#[cfg(test)]
pub const EXTENSAO: &str = "pitaya";
const FORMATO: &str = "pitaya-musica";
const VERSAO: u32 = 1;
const MAX_ENTRADAS: usize = 200;
const MAX_TOTAL: u64 = 4 * 1024 * 1024 * 1024;
const MAX_JSON: u64 = 32 * 1024 * 1024;
const AUDIO: [&str; 4] = ["wav", "flac", "mp3", "ogg"];

#[derive(Serialize, Deserialize)]
struct Manifesto {
    formato: String,
    versao: u32,
    #[serde(default)]
    titulo: String,
    #[serde(default)]
    criado_por: String,
}

type Zip = ZipArchive<BufReader<File>>;

fn eh_audio(nome: &str) -> bool {
    Path::new(nome)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO.contains(&e.to_lowercase().as_str()))
}

/// Nome simples de arquivo de áudio: sem pasta, sem "..", sem caracteres especiais do Windows.
fn nome_seguro(nome: &str) -> bool {
    !nome.is_empty()
        && !nome.starts_with('.')
        && !nome.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        && eh_audio(nome)
}

/// Só são aceitos template.json, stems/<áudio> e vozes/<áudio>.
fn entrada_valida(nome: &str) -> bool {
    match nome.split_once('/') {
        None => nome == "template.json",
        Some(("stems" | "vozes", arq)) => nome_seguro(arq),
        _ => false,
    }
}

fn arquivos_de_faixas(tpl: &Value) -> Result<Vec<String>, String> {
    let lista: Vec<String> = tpl["faixas"]
        .as_array()
        .map(|f| f.iter().filter_map(|x| x["arquivo"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    if lista.is_empty() {
        return Err("Esta música não tem faixas.".into());
    }
    for a in &lista {
        if !a.starts_with("stems/") || !entrada_valida(a) {
            return Err(format!("Faixa com caminho inválido: {a}"));
        }
    }
    Ok(lista)
}

/// Nome sugerido para o arquivo: o título, sem os caracteres que o Windows não aceita.
#[cfg(test)]
pub fn nome_sugerido(titulo: &str) -> String {
    let limpo: String = titulo
        .chars()
        .map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c })
        .collect();
    let limpo = limpo.trim().trim_end_matches('.');
    format!("{}.{EXTENSAO}", if limpo.is_empty() { "musica" } else { limpo })
}

// ---------------------------------------------------------------- gravar
/// Grava a música da `pasta` em `destino`. `vozes` são as pastas de vozes, da menos para a
/// mais importante (a última vence quando há nomes repetidos).
#[cfg(test)]
pub fn exportar(pasta: &Path, vozes: &[PathBuf], destino: &Path) -> Result<(), String> {
    let texto = std::fs::read_to_string(pasta.join("template.json"))
        .map_err(|e| format!("Não consegui ler o template.json: {e}"))?;
    let tpl: Value =
        serde_json::from_str(&texto).map_err(|e| format!("template.json inválido: {e}"))?;
    let faixas = arquivos_de_faixas(&tpl)?;
    let mut locutor: BTreeMap<String, PathBuf> = BTreeMap::new();
    for dir in vozes {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let nome = e.file_name().to_string_lossy().into_owned();
            if e.path().is_file() && nome_seguro(&nome) {
                locutor.insert(nome, e.path());
            }
        }
    }

    // grava ao lado e só troca o nome no fim: um erro no meio não estraga um arquivo que já existia
    let mut parcial = destino.as_os_str().to_owned();
    parcial.push(".parcial");
    let parcial = PathBuf::from(parcial);
    let gravar = || -> Result<(), String> {
        let erro = |e: &dyn std::fmt::Display| format!("Não consegui gravar o arquivo: {e}");
        let mut z = ZipWriter::new(BufWriter::new(File::create(&parcial).map_err(|e| erro(&e))?));
        let json = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let audio = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let man = Manifesto {
            formato: FORMATO.into(),
            versao: VERSAO,
            titulo: tpl["titulo"].as_str().unwrap_or("").into(),
            criado_por: concat!("Pitaya Editor ", env!("CARGO_PKG_VERSION")).into(),
        };
        z.start_file("pitaya.json", json).map_err(|e| erro(&e))?;
        z.write_all(&serde_json::to_vec_pretty(&man).map_err(|e| erro(&e))?).map_err(|e| erro(&e))?;
        z.start_file("template.json", json).map_err(|e| erro(&e))?;
        z.write_all(texto.as_bytes()).map_err(|e| erro(&e))?;
        let mut ja = HashSet::new();
        let stems = faixas.iter().map(|f| (f.clone(), pasta.join(f)));
        let falas = locutor.iter().map(|(n, p)| (format!("vozes/{n}"), p.clone()));
        for (nome, origem) in stems.chain(falas) {
            if !ja.insert(nome.clone()) {
                continue;
            }
            let mut f = File::open(&origem)
                .map_err(|e| format!("Não consegui ler {}: {e}", origem.display()))?;
            z.start_file(nome, audio).map_err(|e| erro(&e))?;
            std::io::copy(&mut f, &mut z).map_err(|e| erro(&e))?;
        }
        let mut w = z.finish().map_err(|e| erro(&e))?;
        w.flush().map_err(|e| erro(&e))?;
        drop(w);
        std::fs::rename(&parcial, destino).map_err(|e| erro(&e))
    };
    let r = gravar();
    if r.is_err() {
        let _ = std::fs::remove_file(&parcial);
    }
    r
}

// ------------------------------------------------------------------- ler
fn ler_json(z: &mut Zip, nome: &str) -> Result<Value, String> {
    let ruim = || "Este arquivo não é um .pitaya válido ou está danificado.".to_string();
    let f = z.by_name(nome).map_err(|_| ruim())?;
    let mut bytes = Vec::new();
    f.take(MAX_JSON + 1).read_to_end(&mut bytes).map_err(|_| ruim())?;
    if bytes.len() as u64 > MAX_JSON {
        return Err(ruim());
    }
    serde_json::from_slice(&bytes).map_err(|_| ruim())
}

/// Abre e confere tudo antes de gravar qualquer coisa no disco.
fn abrir(arquivo: &Path) -> Result<(Zip, Value), String> {
    let ruim = || "Este arquivo não é um .pitaya válido ou está danificado.".to_string();
    let f = File::open(arquivo)
        .map_err(|e| format!("Não consegui abrir {}: {e}", arquivo.display()))?;
    let mut z = ZipArchive::new(BufReader::new(f)).map_err(|_| ruim())?;
    let man: Manifesto =
        serde_json::from_value(ler_json(&mut z, "pitaya.json")?).map_err(|_| ruim())?;
    if man.formato != FORMATO {
        return Err(ruim());
    }
    if man.versao > VERSAO {
        return Err("Este .pitaya foi feito numa versão mais nova do Pitaya. Atualize o app para abrir.".into());
    }
    if z.len() > MAX_ENTRADAS {
        return Err(ruim());
    }
    let mut total = 0u64;
    let mut nomes = HashSet::new();
    for i in 0..z.len() {
        let e = z.by_index_raw(i).map_err(|_| ruim())?;
        total = total.saturating_add(e.size());
        // minúsculas: o Windows trata "A.wav" e "a.wav" como o mesmo arquivo
        let nome = e.name().map_err(|_| ruim())?.into_owned();
        let repetido = !nomes.insert(nome.to_lowercase());
        if repetido || (nome != "pitaya.json" && !entrada_valida(&nome)) {
            return Err(format!("Este .pitaya tem um item inesperado ({nome}) e não foi aberto."));
        }
    }
    if total > MAX_TOTAL {
        return Err("Este .pitaya é grande demais.".into());
    }
    let tpl = ler_json(&mut z, "template.json")?;
    for a in arquivos_de_faixas(&tpl)? {
        if !nomes.contains(&a.to_lowercase()) {
            return Err(format!("Este .pitaya está incompleto: falta {a}."));
        }
    }
    Ok((z, tpl))
}

fn titulo_de(tpl: &Value, arquivo: &Path) -> String {
    match tpl["titulo"].as_str().map(str::trim) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => arquivo.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

#[derive(Serialize)]
pub struct Conteudo {
    pub titulo: String,
    /// música com o mesmo nome que já está na biblioteca
    pub existente: Option<String>,
}

pub fn verificar(arquivo: &Path, base: &Path, slug: fn(&str) -> String) -> Result<Conteudo, String> {
    let (_, tpl) = abrir(arquivo)?;
    let titulo = titulo_de(&tpl, arquivo);
    let pasta = base.join(slug(&titulo));
    let existente = pasta.join("template.json").is_file().then(|| pasta.to_string_lossy().into_owned());
    Ok(Conteudo { titulo, existente })
}

/// Põe a música do `arquivo` na biblioteca e devolve a pasta dela.
/// Se o nome já estiver em uso: com `remover_antiga`, a antiga sai (a função decide como);
/// sem isso, a nova entra como "Título (2)".
pub fn importar(
    arquivo: &Path,
    base: &Path,
    slug: fn(&str) -> String,
    remover_antiga: Option<&dyn Fn(&Path) -> Result<(), String>>,
) -> Result<PathBuf, String> {
    let (mut z, mut tpl) = abrir(arquivo)?;
    let titulo = titulo_de(&tpl, arquivo);
    let raiz = slug(&titulo);
    let mut destino = base.join(&raiz);
    let substituir = remover_antiga.filter(|_| destino.join("template.json").is_file());
    if substituir.is_none() && destino.exists() {
        let n = (2..).find(|n| !base.join(format!("{raiz}-{n}")).exists()).unwrap_or(2);
        destino = base.join(format!("{raiz}-{n}"));
        tpl["titulo"] = format!("{titulo} ({n})").into();
    }

    // o ponto na frente esconde a pasta da lista enquanto os arquivos são gravados
    let temp = base.join(format!(".importando-{}", std::process::id()));
    let mut extrair = || -> Result<(), String> {
        let erro = |e: &dyn std::fmt::Display| format!("Não consegui gravar na biblioteca: {e}");
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(temp.join("stems")).map_err(|e| erro(&e))?;
        let mut resta = MAX_TOTAL;
        for i in 0..z.len() {
            let mut e = z.by_index(i).map_err(|e| erro(&e))?;
            let nome = e.name().map_err(|e| erro(&e))?.into_owned();
            if nome == "pitaya.json" || nome == "template.json" {
                continue;
            }
            if nome.starts_with("vozes/") {
                std::fs::create_dir_all(temp.join("vozes")).map_err(|e| erro(&e))?;
            }
            let mut f = File::create(temp.join(&nome)).map_err(|e| erro(&e))?;
            // o tamanho declarado pode mentir: conta o que sai de verdade
            let n = std::io::copy(&mut (&mut e).take(resta + 1), &mut f)
                .map_err(|_| "Este .pitaya está danificado.".to_string())?;
            if n > resta {
                return Err("Este .pitaya é grande demais.".into());
            }
            resta -= n;
        }
        let texto = serde_json::to_string_pretty(&tpl).map_err(|e| erro(&e))?;
        std::fs::write(temp.join("template.json"), texto).map_err(|e| erro(&e))?;
        // só mexe na música antiga depois que a nova está inteira no disco
        if let Some(remover) = substituir {
            remover(&destino)?;
        }
        std::fs::rename(&temp, &destino).map_err(|e| erro(&e))
    };
    if let Err(e) = extrair() {
        let _ = std::fs::remove_dir_all(&temp);
        return Err(e);
    }
    Ok(destino)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::decode::teste_util::{escrever_wav, PastaTemp};
    use serde_json::json;

    fn slug(t: &str) -> String {
        t.to_lowercase().replace(' ', "-")
    }

    /// Cria <raiz>/biblioteca/samuel e <raiz>/vozes/refrao.wav.
    fn cenario(rotulo: &str) -> (PastaTemp, PathBuf, PathBuf, PathBuf) {
        let raiz = PastaTemp::nova(rotulo);
        let base = raiz.path().join("biblioteca");
        let musica = base.join("samuel");
        let vozes = raiz.path().join("vozes");
        std::fs::create_dir_all(musica.join("stems")).unwrap();
        std::fs::create_dir_all(&vozes).unwrap();
        escrever_wav(&musica.join("stems/drums.wav"), 2, 44100, &[0.25; 200]);
        escrever_wav(&vozes.join("refrao.wav"), 1, 44100, &[0.5; 50]);
        std::fs::write(vozes.join("leia.txt"), "não entra").unwrap();
        std::fs::write(musica.join("template.json.bak"), "não entra").unwrap();
        let tpl = json!({
            "titulo": "Samuel", "bpm": 135.0, "primeiro_tempo_idx": 2, "futuro": [1, 2],
            "faixas": [{"id": "drums", "nome": "Bateria", "arquivo": "stems/drums.wav"}],
            "partes": [{"nome": "Refrão", "inicio_s": 0.0, "fim_s": 1.0}]
        });
        std::fs::write(musica.join("template.json"), tpl.to_string()).unwrap();
        let arq = raiz.path().join("Samuel.pitaya");
        (raiz, base, vozes, arq)
    }

    /// Monta um zip qualquer, para simular arquivos ruins.
    fn zip_com(destino: &Path, itens: &[(&str, &str)]) {
        let mut z = ZipWriter::new(File::create(destino).unwrap());
        for (n, c) in itens {
            z.start_file(*n, SimpleFileOptions::default()).unwrap();
            z.write_all(c.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    const MAN: &str = r#"{"formato":"pitaya-musica","versao":1}"#;
    const TPL: &str = r#"{"titulo":"X","faixas":[{"id":"a","nome":"A","arquivo":"stems/a.wav"}]}"#;

    #[test]
    fn ida_e_volta_preserva_tudo() {
        let (_r, base, vozes, arq) = cenario("pacote-ida");
        let musica = base.join("samuel");
        exportar(&musica, &[vozes.clone()], &arq).unwrap();
        assert!(!arq.with_file_name("Samuel.pitaya.parcial").exists());

        let outra = base.parent().unwrap().join("outro-pc");
        std::fs::create_dir_all(&outra).unwrap();
        let v = verificar(&arq, &outra, slug).unwrap();
        assert_eq!((v.titulo.as_str(), v.existente), ("Samuel", None));
        let p = importar(&arq, &outra, slug, None).unwrap();
        assert_eq!(p, outra.join("samuel"));
        let ler = |q: &Path| -> Value {
            serde_json::from_str(&std::fs::read_to_string(q.join("template.json")).unwrap()).unwrap()
        };
        assert_eq!(ler(&p), ler(&musica), "inclusive os campos que esta versão não conhece");
        for (a, b) in [(musica.join("stems/drums.wav"), "stems/drums.wav"), (vozes.join("refrao.wav"), "vozes/refrao.wav")] {
            assert_eq!(std::fs::read(a).unwrap(), std::fs::read(p.join(b)).unwrap());
        }
        assert!(!p.join("template.json.bak").exists() && !p.join("vozes/leia.txt").exists());
        assert_eq!(std::fs::read_dir(&outra).unwrap().count(), 1, "não pode sobrar pasta temporária");
    }

    #[test]
    fn nome_repetido_duplica_ou_substitui() {
        let (_r, base, vozes, arq) = cenario("pacote-repetido");
        exportar(&base.join("samuel"), &[vozes], &arq).unwrap();
        let ja = base.join("samuel").to_string_lossy().into_owned();
        assert_eq!(verificar(&arq, &base, slug).unwrap().existente, Some(ja));

        let p2 = importar(&arq, &base, slug, None).unwrap();
        assert_eq!(p2, base.join("samuel-2"));
        assert!(std::fs::read_to_string(p2.join("template.json")).unwrap().contains("Samuel (2)"));
        assert_eq!(importar(&arq, &base, slug, None).unwrap(), base.join("samuel-3"));

        std::fs::write(base.join("samuel/marca"), "antiga").unwrap();
        let apagar = |p: &Path| std::fs::remove_dir_all(p).map_err(|e| e.to_string());
        let p = importar(&arq, &base, slug, Some(&apagar)).unwrap();
        assert_eq!(p, base.join("samuel"));
        assert!(!p.join("marca").exists() && p.join("stems/drums.wav").exists());

        // se não der para tirar a antiga, ela continua inteira
        let falha = |_: &Path| Err("em uso".to_string());
        assert_eq!(importar(&arq, &base, slug, Some(&falha)).unwrap_err(), "em uso");
        assert!(base.join("samuel/template.json").exists());
        assert!(!std::fs::read_dir(&base).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with('.')));
    }

    #[test]
    fn recusa_arquivos_ruins_sem_gravar_nada() {
        let raiz = PastaTemp::nova("pacote-ruim");
        let base = raiz.path().join("biblioteca");
        std::fs::create_dir_all(&base).unwrap();
        let arq = raiz.path().join("x.pitaya");
        let fora = TPL.replace("stems/a.wav", "../../segredo.wav");
        let absoluto = TPL.replace("stems/a.wav", "C:/Windows/a.wav");
        let casos: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("sem manifesto", vec![("template.json", TPL), ("stems/a.wav", "x")]),
            ("outro formato", vec![("pitaya.json", r#"{"formato":"outro","versao":1}"#), ("template.json", TPL), ("stems/a.wav", "x")]),
            ("versão futura", vec![("pitaya.json", r#"{"formato":"pitaya-musica","versao":99}"#), ("template.json", TPL), ("stems/a.wav", "x")]),
            ("falta stem", vec![("pitaya.json", MAN), ("template.json", TPL)]),
            ("sai da pasta", vec![("pitaya.json", MAN), ("template.json", TPL), ("stems/a.wav", "x"), ("../fora.wav", "x")]),
            ("sai da pasta 2", vec![("pitaya.json", MAN), ("template.json", TPL), ("stems/a.wav", "x"), ("stems/..\\..\\fora.wav", "x")]),
            ("executável", vec![("pitaya.json", MAN), ("template.json", TPL), ("stems/a.wav", "x"), ("stems/a.exe", "x")]),
            ("nome repetido", vec![("pitaya.json", MAN), ("template.json", TPL), ("stems/a.wav", "x"), ("stems/A.wav", "y")]),
            ("faixa fora", vec![("pitaya.json", MAN), ("template.json", &fora), ("stems/a.wav", "x")]),
            ("faixa absoluta", vec![("pitaya.json", MAN), ("template.json", &absoluto), ("stems/a.wav", "x")]),
        ];
        for (caso, itens) in casos {
            zip_com(&arq, &itens);
            assert!(importar(&arq, &base, slug, None).is_err(), "{caso}");
        }
        std::fs::write(&arq, "isto não é um zip").unwrap();
        assert!(verificar(&arq, &base, slug).is_err());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0);
        assert!(!raiz.path().join("fora.wav").exists());
    }

    #[test]
    fn falha_ao_exportar_nao_estraga_o_arquivo_antigo() {
        let (_r, base, _v, arq) = cenario("pacote-falha");
        std::fs::write(&arq, "versão boa").unwrap();
        std::fs::remove_file(base.join("samuel/stems/drums.wav")).unwrap();
        assert!(exportar(&base.join("samuel"), &[], &arq).is_err());
        assert_eq!(std::fs::read_to_string(&arq).unwrap(), "versão boa");
        assert!(!arq.with_file_name("Samuel.pitaya.parcial").exists());
    }

    /// Com uma música de verdade: PITAYA_MUSICA=<pasta> PITAYA_SAIDA=<pasta> cargo test real -- --ignored
    #[test]
    #[ignore]
    fn ida_e_volta_com_musica_real() {
        let (Ok(m), Ok(s)) = (std::env::var("PITAYA_MUSICA"), std::env::var("PITAYA_SAIDA")) else { return };
        let (m, s) = (PathBuf::from(m), PathBuf::from(s));
        let arq = s.join("musica.pitaya");
        let t = std::time::Instant::now();
        exportar(&m, &[m.join("../../vozes")], &arq).unwrap();
        println!("exportar: {:?}, {} MB", t.elapsed(), std::fs::metadata(&arq).unwrap().len() / 1_000_000);
        let t = std::time::Instant::now();
        let p = importar(&arq, &s.join("volta"), crate::library::slug, None).unwrap();
        println!("importar: {:?} em {}", t.elapsed(), p.display());
    }
    #[test]
    fn nome_sugerido_tira_caracteres_proibidos() {
        assert_eq!(nome_sugerido("AC/DC: Ao Vivo?"), "AC-DC- Ao Vivo-.pitaya");
        assert_eq!(nome_sugerido("Refrão."), "Refrão.pitaya");
        assert_eq!(nome_sugerido("  "), "musica.pitaya");
    }
}
