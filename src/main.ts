import { invoke } from "@tauri-apps/api/core";
import { iniciarApoio } from "./apoio";
import { iniciarSobre } from "./sobre";

interface Parte { nome: string; inicio_s: number; fim_s: number; confianca: number }
interface InfoMusica {
  pasta: string; titulo: string; duracao_s: number; bpm: number; antecedencia_batidas: number;
  faixas: { id: string; nome: string }[]; partes: Parte[]; avisos: string[]; picos: number[];
}
interface ItemBiblioteca { pasta: string; titulo: string; bpm: number; duracao_s: number }
interface Estado { tocando: boolean; contando: boolean; posicao_s: number; erro: string | null }
interface Conteudo { titulo: string; existente: string | null }

// cores das partes: sem rosa nem verde, reservados para "já tocado" e "cursor/aviso de voz"
const CORES = ["#5b8def", "#f5a524", "#a78bfa", "#22d3ee", "#facc15", "#94a3b8"];
const ROSA = "#ff007f";
const CINZA_ONDA = "rgba(179, 179, 179, 0.38)";

const svg = (corpo: string, tam = 24) =>
  `<svg viewBox="0 0 24 24" width="${tam}" height="${tam}" fill="currentColor" aria-hidden="true">${corpo}</svg>`;
const traco = (d: string) =>
  `<path d="${d}" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>`;
/** Seta em volta de um 5: pular 5 segundos para trás ou para a frente. */
function pulo(frente: boolean): string {
  const seta = traco("M11.5 4.5a8 8 0 1 1-7.4 5M11.5 4.5 14.6 1.6M11.5 4.5l3.1 2.9");
  return svg((frente ? `<g transform="matrix(-1 0 0 1 24 0)">${seta}</g>` : seta) +
    '<text x="12" y="16.2" text-anchor="middle" font-size="10" font-weight="700">5</text>', 28);
}
const ICONES = {
  tocar: svg('<path d="M8 5.14v13.72a1 1 0 0 0 1.5.86l11-6.86a1 1 0 0 0 0-1.72l-11-6.86A1 1 0 0 0 8 5.14Z"/>', 28),
  pausar: svg('<rect x="6" y="5" width="4" height="14" rx="1.2"/><rect x="14" y="5" width="4" height="14" rx="1.2"/>', 28),
  inicio: svg('<rect x="5" y="5" width="2.6" height="14" rx="1.2"/><path d="M19 5.6v12.8a.8.8 0 0 1-1.25.66l-9-6.4a.8.8 0 0 1 0-1.32l9-6.4A.8.8 0 0 1 19 5.6Z"/>'),
  voltar5: pulo(false),
  avancar5: pulo(true),
  voltar: svg(traco("M14.5 5.5 8 12l6.5 6.5")),
  metro: svg(traco("M8.5 4h7l3 16h-13zM12 15l5-9M6.5 15h11")),
  voz: svg(traco("M12 4a3 3 0 0 1 3 3v4a3 3 0 0 1-6 0V7a3 3 0 0 1 3-3ZM6 11a6 6 0 0 0 12 0M12 17v3")),
  lixeira: svg(traco("M4.5 7h15M9.5 7V4.5h5V7M6.5 7l.9 12.5h9.2L17.5 7M10.2 10.5v5.5M13.8 10.5v5.5"), 22),
};

// ------------------------------------------------------------------- ajustes
/** Ajustes que continuam valendo ao fechar o app. */
const ajustes = { master: 1, metroOn: false, metroVol: 0.6, acento: false, guiaOn: true, guiaVol: 0.9, contagem: 4 };
try {
  Object.assign(ajustes, JSON.parse(localStorage.getItem("pitaya.ajustes") ?? "{}"));
} catch { /* ajuste estragado: fica o padrão */ }
const guardar = () => localStorage.setItem("pitaya.ajustes", JSON.stringify(ajustes));

let info: InfoMusica | null = null;
let abrindo = false;
let estado: Estado = { tocando: false, contando: false, posicao_s: 0, erro: null };
let arrastando: number | null = null;
let ultimaParte = -2;

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

function h<K extends keyof HTMLElementTagNameMap>(
  tag: K, props: Record<string, unknown> = {}, ...filhos: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  const { class: classe, ...resto } = props;
  if (classe) el.className = classe as string;
  Object.assign(el, resto);
  el.append(...filhos);
  return el;
}

function fmt(s: number): string {
  const t = Math.max(0, Math.floor(s));
  return `${Math.floor(t / 60)}:${String(t % 60).padStart(2, "0")}`;
}

const noPlayer = () => $("app").classList.contains("player-ativo");

function aviso(msg: string, tipo: "" | "erro" | "aviso" = "") {
  for (const id of ["status", "statusPlayer"]) {
    $(id).textContent = msg;
    $(id).className = "status" + (tipo ? " " + tipo : "");
  }
}

async function chamar<T>(cmd: string, args?: Record<string, unknown>): Promise<T | undefined> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    aviso(String(e), "erro");
    return undefined;
  }
}

/** Pergunta com botões. Devolve o valor do botão tocado; vazio = cancelou. */
let responder: (valor: string) => void = () => {};
function perguntar(titulo: string, texto: string, botoes: [string, string, string?][]): Promise<string> {
  const dlg = $<HTMLDialogElement>("pergunta");
  $("perguntaTitulo").textContent = titulo;
  $("perguntaTexto").textContent = texto;
  $("perguntaBotoes").replaceChildren(...botoes.map(([valor, rotulo, classe]) => {
    const b = h("button", { class: `botao ${classe ?? ""}` }, rotulo);
    b.addEventListener("click", () => fecharPergunta(valor));
    return b;
  }));
  dlg.showModal();
  return new Promise((ok) => { responder = ok; });
}
function fecharPergunta(valor: string) {
  $<HTMLDialogElement>("pergunta").close();
  const r = responder;
  responder = () => {};
  r(valor);
}

// ---------------------------------------------------------------- biblioteca
async function atualizarBiblioteca() {
  const itens = await chamar<ItemBiblioteca[]>("listar_biblioteca");
  if (!itens) return;
  $("lista").replaceChildren(...(itens.length === 0
    ? [h("li", { class: "vazia" },
        h("strong", {}, "Nenhuma música ainda"),
        h("span", {}, "No Pitaya Editor, use Exportar .pitaya, passe o arquivo para o celular e toque no botão abaixo."))]
    : itens.map((it) => {
        const abrir = h("button", { class: "item-abrir" },
          h("span", { class: "item-titulo" }, it.titulo),
          h("span", { class: "item-meta" }, `${Math.round(it.bpm)} BPM · ${fmt(it.duracao_s)}`));
        const apagar = h("button", { class: "item-excluir", ariaLabel: `Excluir ${it.titulo}`, innerHTML: ICONES.lixeira });
        abrir.addEventListener("click", () => void abrirMusica(it.pasta));
        apagar.addEventListener("click", () => void excluir(it));
        return h("li", { class: "item" + (it.pasta === info?.pasta ? " ativo" : "") }, abrir, apagar);
      })));
}

async function excluir(it: ItemBiblioteca) {
  if (abrindo) return;
  const r = await perguntar("Excluir música",
    `Excluir "${it.titulo}" deste celular? Para ter a música de volta, será preciso abrir o arquivo .pitaya de novo.`,
    [["", "Cancelar"], ["sim", "Excluir", "perigo"]]);
  if (!r) return;
  if (info?.pasta === it.pasta) {
    await chamar("pausar");
    info = null;
  }
  await chamar("excluir_musica", { pasta: it.pasta });
  await atualizarBiblioteca();
}

function ocupar(sim: boolean) {
  abrindo = sim;
  $("app").classList.toggle("ocupado", sim);
}

async function abrirArquivo() {
  if (abrindo) return;
  ocupar(true);
  aviso("Escolha o arquivo .pitaya. A cópia pode levar alguns segundos.");
  let pasta = "";
  try {
    const c = await invoke<Conteudo | null>("escolher_pitaya");
    aviso("");
    if (!c) return;
    let substituir = false;
    if (c.existente) {
      const r = await perguntar("Música já existe", `"${c.titulo}" já está neste celular. O que fazer com o arquivo novo?`,
        [["substituir", "Substituir a antiga", "destaque"], ["duas", "Manter as duas"], ["", "Cancelar"]]);
      if (!r) {
        await invoke("descartar_escolhido");
        return;
      }
      substituir = r === "substituir";
    }
    if (substituir && info?.pasta === c.existente) {
      await invoke("pausar");
      info = null;
    }
    aviso(`Guardando "${c.titulo}"…`);
    pasta = await invoke<string>("importar_pitaya", { substituir });
    aviso("");
    await atualizarBiblioteca();
  } catch (e) {
    aviso(String(e), "erro");
  } finally {
    ocupar(false);
  }
  if (pasta) await abrirMusica(pasta);
}

async function abrirMusica(pasta: string) {
  if (abrindo) return;
  if (info?.pasta === pasta) {
    irParaPlayer();
    return;
  }
  ocupar(true);
  info = null; // a anterior sai da memória
  aviso("Carregando as faixas…");
  const r = await chamar<InfoMusica>("carregar_musica", { pasta });
  ocupar(false);
  if (!r) return;
  info = r;
  estado = { tocando: false, contando: false, posicao_s: 0, erro: null };
  aviso(r.avisos.length > 0 ? `Pronta, mas ${r.avisos[0]}` : "", "aviso");
  irParaPlayer();
  montarPlayer();
  await enviarAjustes();
  void atualizarBiblioteca();
}

/** O botão Voltar do Android volta para a lista em vez de fechar o app. */
function irParaPlayer() {
  if (noPlayer()) return;
  $("app").classList.add("player-ativo");
  history.pushState({ player: true }, "");
  desenhar();
}

// -------------------------------------------------------------------- player
function montarPlayer() {
  if (!info) return;
  const musica = info;
  $("titulo").textContent = musica.titulo;
  $("meta").textContent = `${musica.bpm.toFixed(1)} BPM · ${musica.faixas.length} faixas`;
  $("total").textContent = `de ${fmt(musica.duracao_s)}`;
  document.querySelector(".palco")!.scrollTop = 0;

  $("mixer").replaceChildren(...musica.faixas.map((f, i) => {
    const e = { volume: 1, mudo: false, solo: false };
    const vol = h("input", { type: "range", min: "0", max: "1.5", step: "0.01", value: "1", ariaLabel: `Volume: ${f.nome}` });
    const pct = h("span", { class: "pct" }, "100%");
    const mudo = h("button", { class: "botao mini mudo", ariaLabel: `Mudo: ${f.nome}` }, "M");
    const solo = h("button", { class: "botao mini solo", ariaLabel: `Solo: ${f.nome}` }, "S");
    const enviar = () => {
      pct.textContent = `${Math.round(e.volume * 100)}%`;
      mudo.classList.toggle("on-mudo", e.mudo);
      solo.classList.toggle("on-solo", e.solo);
      void chamar("definir_faixa", { indice: i, ...e });
    };
    vol.addEventListener("input", () => { e.volume = Number(vol.value); enviar(); });
    mudo.addEventListener("click", () => { e.mudo = !e.mudo; enviar(); });
    solo.addEventListener("click", () => { e.solo = !e.solo; enviar(); });
    preencher(vol);
    return h("div", { class: "faixa" }, h("div", { class: "faixa-nome" }, f.nome), vol, pct, mudo, solo);
  }));

  $("partes").replaceChildren(...musica.partes.map((p, i) => {
    const el = h("div", { class: "parte" });
    el.style.left = `${(p.inicio_s / musica.duracao_s) * 100}%`;
    el.style.width = `${((p.fim_s - p.inicio_s) / musica.duracao_s) * 100}%`;
    el.style.setProperty("--cor", CORES[i % CORES.length]);
    return el;
  }));
  ultimaParte = -2;
  $("cartoes").scrollLeft = 0;
  $("cartoes").replaceChildren(...musica.partes.map((p, i) => {
    const el = h("button", { class: "cartao" },
      h("span", { class: "cartao-nome" }, p.nome),
      h("span", { class: "cartao-tempo" }, fmt(p.inicio_s)));
    el.style.setProperty("--cor", CORES[i % CORES.length]);
    el.addEventListener("click", () => void irParaParte(p));
    return el;
  }));
  desenhar();
}

/** Tocando, entra no aviso de voz da parte (4 batidas antes). Parado, para bem no começo dela:
 *  o Tocar fala o nome e faz a contagem. */
async function irParaParte(p: Parte) {
  if (!info) return;
  const antes = estado.tocando && info.bpm > 0 ? (info.antecedencia_batidas * 60) / info.bpm : 0;
  await irPara(Math.max(0, p.inicio_s - antes));
}
async function irPara(segundos: number) {
  estado.posicao_s = segundos;
  desenhar();
  await chamar("ir_para", { segundos });
}

/** Pula alguns segundos a partir de onde a música está; toques seguidos somam. */
async function pular(segundos: number) {
  if (info) await irPara(Math.min(info.duracao_s, Math.max(0, estado.posicao_s + segundos)));
}

async function alternarTocar() {
  if (!info) return;
  if (estado.tocando) await chamar("pausar");
  else await chamar("tocar", { contagem: ajustes.contagem });
}

/** Pinta a parte preenchida do controle deslizante (a variável --p é lida pelo CSS). */
function preencher(el: HTMLInputElement) {
  el.style.setProperty("--p", `${((Number(el.value) - Number(el.min)) / (Number(el.max) - Number(el.min))) * 100}%`);
}

const pct = (v: number) => `${Math.round(v * 100)}%`;
const rotular = (id: string, icone: string, texto: string) => { $(id).innerHTML = `${icone}<span>${texto}</span>`; };

function mostrarAjustes() {
  for (const [id, v] of [["masterVol", ajustes.master], ["metroVol", ajustes.metroVol], ["guiaVol", ajustes.guiaVol]] as const) {
    const el = $<HTMLInputElement>(id);
    el.value = String(v);
    preencher(el);
  }
  $("masterPct").textContent = pct(ajustes.master);
  $("metroPct").textContent = pct(ajustes.metroVol);
  $("guiaPct").textContent = pct(ajustes.guiaVol);
  $("metro").classList.toggle("on", ajustes.metroOn);
  $("guia").classList.toggle("on", ajustes.guiaOn);
  $("acento").classList.toggle("on", ajustes.acento);
  rotular("contagem", `<b class="numero">${ajustes.contagem}</b>`, "Contagem");
}
const enviarMaster = () => chamar("definir_master", { volume: ajustes.master });
const enviarMetro = () => chamar("definir_metronomo", { ativo: ajustes.metroOn, volume: ajustes.metroVol, acento: ajustes.acento });
const enviarGuia = () => chamar("definir_guia", { ativo: ajustes.guiaOn, volume: ajustes.guiaVol });
const enviarAjustes = () => Promise.all([enviarMaster(), enviarMetro(), enviarGuia()]);

function mudar(valores: Partial<typeof ajustes>, enviar?: () => Promise<unknown>) {
  Object.assign(ajustes, valores);
  guardar();
  mostrarAjustes();
  void enviar?.();
}

// ------------------------------------------------------------------- desenho
function desenhar() {
  if (!info) return;
  const pos = arrastando ?? estado.posicao_s;
  $("tempo").textContent = fmt(pos);
  $("cabeca").style.left = `${Math.min(100, (pos / info.duracao_s) * 100)}%`;
  const botao = $("tocar");
  const modo = estado.contando ? "contando" : estado.tocando ? "tocando" : "parado";
  if (botao.dataset.modo !== modo) {
    botao.dataset.modo = modo;
    rotular("tocar", modo === "parado" ? ICONES.tocar : ICONES.pausar,
      modo === "parado" ? "Tocar" : modo === "contando" ? "Contagem" : "Pausar");
  }
  const i = info.partes.findIndex((p) => pos >= p.inicio_s - 0.02 && pos < p.fim_s - 0.02);
  if (i !== ultimaParte) {
    ultimaParte = i;
    $("parteAtual").textContent = info.partes[i]?.nome ?? "";
    const seguinte = i >= 0 ? info.partes[i + 1] : undefined;
    $("proxima").textContent = seguinte ? `depois: ${seguinte.nome}` : "";
    const fita = $("cartoes");
    [...fita.children].forEach((el, k) => el.classList.toggle("ativo", k === i));
    const alvo = fita.children[i] as HTMLElement | undefined;
    if (alvo) fita.scrollTo({ left: alvo.offsetLeft - (fita.clientWidth - alvo.clientWidth) / 2, behavior: "smooth" });
  }
  desenharOnda(pos);
}

/** Só redesenha quando uma barra muda de cor: poupa bateria no celular. */
let ondaPronta = "";
function desenharOnda(pos: number) {
  if (!info) return;
  const cv = $<HTMLCanvasElement>("onda");
  const w = cv.clientWidth;
  const alt = cv.clientHeight;
  if (w === 0 || alt === 0) return;
  const barras = Math.max(20, Math.floor(w / 4));
  const tocadas = Math.ceil((pos / info.duracao_s) * barras);
  const chave = `${info.pasta}|${w}|${alt}|${tocadas}`;
  if (chave === ondaPronta) return;
  ondaPronta = chave;
  const dpr = window.devicePixelRatio || 1;
  cv.width = Math.round(w * dpr);
  cv.height = Math.round(alt * dpr);
  const ctx = cv.getContext("2d");
  if (!ctx) return;
  ctx.scale(dpr, dpr);
  const n = info.picos.length;
  for (let b = 0; b < barras; b++) {
    const ini = Math.floor((b * n) / barras);
    const fim = Math.max(ini + 1, Math.floor(((b + 1) * n) / barras));
    const m = Math.max(0, ...info.picos.slice(ini, fim));
    const meia = Math.max(1.5, Math.pow(m, 0.75) * (alt / 2 - 8));
    ctx.fillStyle = b < tocadas ? ROSA : CINZA_ONDA;
    ctx.fillRect(b * 4, alt / 2 - meia, 3, meia * 2);
  }
}

function ligarLinha() {
  const linha = $("linha");
  const tempoEm = (x: number) => {
    const r = linha.getBoundingClientRect();
    return Math.min(1, Math.max(0, (x - r.left) / r.width)) * (info?.duracao_s ?? 0);
  };
  linha.addEventListener("pointerdown", (ev) => {
    if (!info) return;
    linha.setPointerCapture(ev.pointerId);
    arrastando = tempoEm(ev.clientX);
    desenhar();
  });
  linha.addEventListener("pointermove", (ev) => {
    if (arrastando === null) return;
    arrastando = tempoEm(ev.clientX);
    desenhar();
  });
  linha.addEventListener("pointerup", () => {
    const t = arrastando;
    arrastando = null;
    if (t !== null) void irPara(t);
  });
  linha.addEventListener("pointercancel", () => { arrastando = null; });
}

/** Janelas que o botão Voltar do Android fecha, em vez de sair do app. */
const janelas: HTMLDialogElement[] = [];
function abrirJanela(dlg: HTMLDialogElement) {
  if (dlg.open) return;
  janelas.push(dlg);
  history.pushState({ janela: true }, "");
  dlg.showModal();
  dlg.scrollTop = 0;
}

// -------------------------------------------------------------------- início
window.addEventListener("DOMContentLoaded", () => {
  $("voltar").innerHTML = ICONES.voltar;
  rotular("parar", ICONES.inicio, "Início");
  rotular("metro", ICONES.metro, "Metrônomo");
  rotular("guia", ICONES.voz, "Voz guia");
  $("voltar5").innerHTML = `${ICONES.voltar5}<span>Voltar 5 s</span>`;
  $("avancar5").innerHTML = `<span>Avançar 5 s</span>${ICONES.avancar5}`;
  $("voltar5").addEventListener("click", () => void pular(-5));
  $("avancar5").addEventListener("click", () => void pular(5));
  mostrarAjustes();

  $("abrir").addEventListener("click", () => void abrirArquivo());
  $("voltar").addEventListener("click", () => history.back());
  window.addEventListener("popstate", () => {
    const aberta = janelas.pop();
    if (aberta) aberta.close();
    else $("app").classList.remove("player-ativo");
  });
  for (const id of ["sobre", "apoio"]) {
    $(id).addEventListener("cancel", (ev) => { ev.preventDefault(); history.back(); });
  }
  iniciarSobre(abrirJanela);
  iniciarApoio(abrirJanela);
  $("pergunta").addEventListener("cancel", (ev) => { ev.preventDefault(); fecharPergunta(""); });

  $("tocar").addEventListener("click", () => void alternarTocar());
  $("parar").addEventListener("click", async () => { await chamar("pausar"); await irPara(0); });
  $("metro").addEventListener("click", () => mudar({ metroOn: !ajustes.metroOn }, enviarMetro));
  $("acento").addEventListener("click", () => mudar({ acento: !ajustes.acento }, enviarMetro));
  $("guia").addEventListener("click", () => mudar({ guiaOn: !ajustes.guiaOn }, enviarGuia));
  $("contagem").addEventListener("click", () =>
    mudar({ contagem: ajustes.contagem === 4 ? 0 : ajustes.contagem === 0 ? 2 : 4 }));

  document.addEventListener("input", (ev) => {
    const el = ev.target;
    if (!(el instanceof HTMLInputElement) || el.type !== "range") return;
    preencher(el);
    const v = Number(el.value);
    if (el.id === "masterVol") mudar({ master: v }, enviarMaster);
    if (el.id === "metroVol") mudar({ metroVol: v }, enviarMetro);
    if (el.id === "guiaVol") mudar({ guiaVol: v }, enviarGuia);
  });
  ligarLinha();
  new ResizeObserver(() => desenhar()).observe($("linha"));

  // pergunta o estado 15 vezes por segundo, uma de cada vez
  let perguntando = false;
  let erroSom: string | null = null;
  setInterval(async () => {
    if (!info || perguntando || document.hidden) return;
    perguntando = true;
    try {
      const e = await invoke<Estado>("estado");
      if (info) {
        estado = e;
        if (noPlayer()) desenhar();
        if (e.erro !== erroSom) { erroSom = e.erro; aviso(e.erro ?? "", "erro"); }
      }
    } catch { /* falha pontual */ } finally {
      perguntando = false;
    }
  }, 66);

  void atualizarBiblioteca();
});
