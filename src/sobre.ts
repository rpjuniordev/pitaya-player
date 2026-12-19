// Janela "Sobre": versão, autoria, licença (LICENSE) e créditos (CREDITOS.md).
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import CREDITOS from "../CREDITOS.md?raw";
import LICENCA from "../LICENSE?raw";

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

function elemento(tag: string, filhos: (Node | string)[] = []): HTMLElement {
  const el = document.createElement(tag);
  el.append(...filhos);
  return el;
}

/** Só o que o CREDITOS.md usa: títulos, parágrafos e tabelas. */
function montarMarkdown(md: string): HTMLElement[] {
  const limpo = (s: string) => s.replace(/`/g, "").trim();
  return md.replace(/\r/g, "").split(/\n{2,}/).map((b) => b.trim()).filter(Boolean).map((bloco) => {
    const titulo = /^(#+) (.+)$/.exec(bloco);
    if (titulo) return elemento(titulo[1].length === 1 ? "h3" : "h4", [titulo[2]]);
    if (!bloco.startsWith("|")) return elemento("p", [limpo(bloco.replace(/\n/g, " "))]);
    const linhas = bloco.split("\n").filter((l) => !/^\|[-| ]+\|$/.test(l));
    return elemento("table", linhas.map((l, i) =>
      elemento("tr", l.slice(1, -1).split("|").map((c) => elemento(i ? "td" : "th", [limpo(c)])))));
  });
}

export function iniciarSobre(abrirJanela: (dlg: HTMLDialogElement) => void) {
  const texto = $("sobreTexto");
  const mostrar = (creditos: boolean) => {
    $("abaLicenca").classList.toggle("on", !creditos);
    $("abaCreditos").classList.toggle("on", creditos);
    texto.replaceChildren(...(creditos ? montarMarkdown(CREDITOS) : [elemento("pre", [LICENCA])]));
    texto.scrollTop = 0;
  };
  getVersion().then((v) => { $("sobreVersao").textContent = v; }).catch(() => {});
  $("abaLicenca").addEventListener("click", () => mostrar(false));
  $("abaCreditos").addEventListener("click", () => mostrar(true));
  $("sobreSite").addEventListener("click", () => {
    $("sobreMsg").textContent = "";
    invoke("abrir_site").catch((e) => { $("sobreMsg").textContent = String(e); });
  });
  $("abrirSobre").addEventListener("click", () => { mostrar(false); abrirJanela($("sobre")); });
  $("sobreFechar").addEventListener("click", () => history.back());
}
