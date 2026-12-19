// Pitaya Player: toca no celular as músicas .pitaya feitas no Pitaya Editor.
//
// Tudo fica na pasta particular do app: <dados>/biblioteca (músicas) e <dados>/vozes.

mod decode;
mod library;
mod mixer;
mod output;
mod pacote;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_fs::{FsExt, OpenOptions};
use tauri_plugin_opener::OpenerExt;

use mixer::Cmd;
use output::Engine;

struct AppState {
    engine: Result<Engine, String>,
    /// evita duas cargas ou importações ao mesmo tempo (memória do celular)
    ocupado: Arc<Mutex<()>>,
}

impl AppState {
    fn engine(&self) -> Result<&Engine, String> {
        self.engine.as_ref().map_err(|e| e.clone())
    }
}

#[derive(Serialize)]
struct Estado {
    tocando: bool,
    contando: bool,
    posicao_s: f64,
    /// problema com a saída de som, se houver
    erro: Option<String>,
}

// ------------------------------------------------------------ pastas do app
fn dados(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map_err(|e| format!("Não achei a pasta do app: {e}"))
}

fn biblioteca(app: &AppHandle) -> Result<PathBuf, String> {
    let p = dados(app)?.join("biblioteca");
    std::fs::create_dir_all(&p).map_err(|e| format!("Não consegui criar a biblioteca: {e}"))?;
    Ok(p)
}

/// Cópia de trabalho do .pitaya escolhido (o Android só entrega o conteúdo, não um caminho).
fn arquivo_escolhido(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(dados(app)?.join("escolhido.pitaya"))
}

/// Vozes guia que vão dentro do app; as de uma versão anterior são trocadas ao abrir.
fn instalar_vozes(dir: &Path) -> std::io::Result<()> {
    macro_rules! vozes {
        ($($nome:literal),*) => {
            [$(($nome, include_bytes!(concat!("../vozes/", $nome)).as_slice())),*]
        };
    }
    std::fs::create_dir_all(dir)?;
    for (nome, dados) in vozes![
        "ataque.wav", "cresce.wav", "crescendo.wav", "desce-o-tom.wav", "dois.wav",
        "final.wav", "grande-pausa.wav", "instrumental.wav", "interludio.wav", "intro.wav",
        "pausa.wav", "ponte.wav", "pos-refrao.wav", "pre-refrao.wav", "quatro.wav",
        "refrao.wav", "repete.wav", "saida.wav", "segura.wav", "sobe-o-tom.wav",
        "solo.wav", "suave.wav", "tres.wav", "ultima-vez.wav", "um.wav",
        "verso.wav"
    ] {
        let p = dir.join(nome);
        if !std::fs::read(&p).is_ok_and(|atual| atual == dados) {
            std::fs::write(p, dados)?;
        }
    }
    Ok(())
}

/// Sobras de uma importação interrompida (app fechado no meio).
fn limpar_sobras(base: &Path, escolhido: &Path) {
    let _ = std::fs::remove_file(escolhido);
    for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(".importando-") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

// ------------------------------------------------------------ biblioteca
#[tauri::command(async)]
fn listar_biblioteca(app: AppHandle) -> Result<Vec<library::ItemBiblioteca>, String> {
    library::listar(&biblioteca(&app)?)
}

/// Apaga do celular a música e os arquivos dela.
#[tauri::command(async)]
fn excluir_musica(app: AppHandle, pasta: String) -> Result<(), String> {
    let alvo = library::pasta_para_excluir(&biblioteca(&app)?, Path::new(&pasta))?;
    std::fs::remove_dir_all(alvo).map_err(|e| format!("Não consegui excluir: {e}"))
}

/// Abre o seletor de arquivos e copia o escolhido para dentro do app. None = cancelou.
#[tauri::command(async)]
fn escolher_pitaya(app: AppHandle, state: State<'_, AppState>) -> Result<Option<pacote::Conteudo>, String> {
    // sem filtro no celular: o Android não conhece a extensão .pitaya e esconderia os arquivos
    let dialogo = app.dialog().file().set_title("Abrir música do Pitaya");
    #[cfg(desktop)]
    let dialogo = dialogo.add_filter("Música do Pitaya", &["pitaya"]);
    let Some(origem) = dialogo.blocking_pick_file() else { return Ok(None) };

    let _vez = state.ocupado.lock().map_err(|e| e.to_string())?;
    let destino = arquivo_escolhido(&app)?;
    let mut ler = OpenOptions::new();
    ler.read(true);
    let copiar = || -> std::io::Result<()> {
        let mut de = app.fs().open(origem, ler)?;
        let mut para = std::fs::File::create(&destino)?;
        std::io::copy(&mut de, &mut para)?;
        Ok(())
    };
    let r = copiar()
        .map_err(|e| format!("Não consegui ler o arquivo (há espaço livre no celular?): {e}"))
        .and_then(|_| pacote::verificar(&destino, &biblioteca(&app)?, library::slug));
    if r.is_err() {
        let _ = std::fs::remove_file(&destino);
    }
    r.map(Some)
}

/// Põe na biblioteca o arquivo escolhido e devolve a pasta da música.
#[tauri::command(async)]
fn importar_pitaya(app: AppHandle, state: State<'_, AppState>, substituir: bool) -> Result<String, String> {
    let _vez = state.ocupado.lock().map_err(|e| e.to_string())?;
    let arquivo = arquivo_escolhido(&app)?;
    let apagar = |p: &Path| {
        std::fs::remove_dir_all(p).map_err(|e| format!("Não consegui apagar a versão antiga: {e}"))
    };
    let remover: Option<&dyn Fn(&Path) -> Result<(), String>> =
        if substituir { Some(&apagar) } else { None };
    let r = pacote::importar(&arquivo, &biblioteca(&app)?, library::slug, remover);
    let _ = std::fs::remove_file(&arquivo);
    r.map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command(async)]
fn descartar_escolhido(app: AppHandle) {
    if let Ok(p) = arquivo_escolhido(&app) {
        let _ = std::fs::remove_file(p);
    }
}

// ------------------------------------------------------------ tocar
#[tauri::command(async)]
fn carregar_musica(app: AppHandle, state: State<'_, AppState>, pasta: String) -> Result<library::InfoMusica, String> {
    let _vez = state.ocupado.lock().map_err(|e| e.to_string())?;
    let motor = state.engine()?;
    // solta a música anterior antes: duas juntas podem não caber na memória do celular
    motor.send(Cmd::Unload)?;
    let vozes = dados(&app)?.join("vozes");
    let c = library::carregar(Path::new(&pasta), &vozes)?;
    motor.send(Cmd::Load(Arc::new(c.song)))?;
    motor.send(Cmd::Cues(c.cues))?;
    motor.send(Cmd::Contagem(c.contagem))?;
    Ok(c.info)
}

#[tauri::command]
fn tocar(state: State<'_, AppState>, contagem: u32) -> Result<(), String> {
    state.engine()?.send(Cmd::Play { count_in: contagem.min(8) })
}

#[tauri::command]
fn pausar(state: State<'_, AppState>) -> Result<(), String> {
    state.engine()?.send(Cmd::Pause)
}

#[tauri::command]
fn ir_para(state: State<'_, AppState>, segundos: f64) -> Result<(), String> {
    state.engine()?.send(Cmd::Seek(segundos))
}

#[tauri::command]
fn definir_faixa(
    state: State<'_, AppState>,
    indice: usize,
    volume: f32,
    mudo: bool,
    solo: bool,
) -> Result<(), String> {
    state.engine()?.send(Cmd::Track { index: indice, gain: volume, mute: mudo, solo })
}

/// Volume geral das faixas (não mexe no metrônomo nem na voz guia).
#[tauri::command]
fn definir_master(state: State<'_, AppState>, volume: f32) -> Result<(), String> {
    state.engine()?.send(Cmd::Master(volume))
}

#[tauri::command]
fn definir_metronomo(state: State<'_, AppState>, ativo: bool, volume: f32, acento: bool) -> Result<(), String> {
    let motor = state.engine()?;
    motor.send(Cmd::Accent(acento))?;
    motor.send(Cmd::Metronome { on: ativo, gain: volume })
}

#[tauri::command]
fn definir_guia(state: State<'_, AppState>, ativo: bool, volume: f32) -> Result<(), String> {
    state.engine()?.send(Cmd::Guide { on: ativo, gain: volume })
}

#[tauri::command]
fn estado(state: State<'_, AppState>) -> Result<Estado, String> {
    let s = &state.engine()?.shared;
    Ok(Estado {
        tocando: s.playing(),
        contando: s.counting(),
        posicao_s: s.position_s(),
        erro: s.erro(),
    })
}

/// Abre o site oficial no navegador. O endereço é fixo aqui, nunca vem da tela.
#[tauri::command(async)]
fn abrir_site(app: AppHandle) -> Result<(), String> {
    app.opener()
        .open_url("https://github.com/rpjuniordev/pitaya-player", None::<&str>)
        .map_err(|e| format!("Não consegui abrir o navegador: {e}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState { engine: Engine::start(), ocupado: Arc::new(Mutex::new(())) })
        .setup(|app| {
            let app = app.handle();
            limpar_sobras(&biblioteca(app)?, &arquivo_escolhido(app)?);
            if let Err(e) = instalar_vozes(&dados(app)?.join("vozes")) {
                eprintln!("[Pitaya] vozes: {e}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            listar_biblioteca,
            excluir_musica,
            escolher_pitaya,
            importar_pitaya,
            descartar_escolhido,
            carregar_musica,
            tocar,
            pausar,
            ir_para,
            definir_faixa,
            definir_master,
            definir_metronomo,
            definir_guia,
            estado,
            abrir_site
        ])
        .run(tauri::generate_context!())
        .expect("erro ao iniciar o Pitaya Player");
}
