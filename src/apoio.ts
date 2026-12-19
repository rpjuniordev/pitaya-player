// Janela "Apoie o Pitaya": QR Code Pix (BR Code estático, sem valor) e "copia e cola".
import qrcode from "qrcode-generator";

/** Único lugar com os dados do Pix. Chave vazia esconde os botões de apoio. */
const APOIO = {
  chave: "0c4bccea-d8e2-4860-ad8f-464a010a6acf",
  nome: "RONALDO JR",
  cidade: "BRASIL",
};

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** Código do Banco Central (EMV): cada campo é ID + tamanho + valor. Sem o campo 54, o valor é livre. */
function pixCopiaECola({ chave, nome, cidade }: typeof APOIO): string {
  const limpar = (s: string, n: number) => s.normalize("NFD").replace(/[\u0300-\u036f]/g, "")
    .replace(/[^A-Za-z0-9 ]/g, "").toUpperCase().slice(0, n);
  const campo = (id: string, v: string) => id + String(v.length).padStart(2, "0") + v;
  const conta = campo("00", "br.gov.bcb.pix") + campo("01", chave.trim());
  const s = campo("00", "01") + campo("26", conta) + campo("52", "0000") + campo("53", "986") +
    campo("58", "BR") + campo("59", limpar(nome, 25)) + campo("60", limpar(cidade, 15)) +
    campo("62", campo("05", "***")) + "6304";
  let crc = 0xffff; // CRC16-CCITT (polinômio 0x1021, início 0xFFFF)
  for (const ch of new TextEncoder().encode(s)) {
    crc ^= ch << 8;
    for (let i = 0; i < 8; i++) crc = crc & 0x8000 ? ((crc << 1) ^ 0x1021) & 0xffff : (crc << 1) & 0xffff;
  }
  return s + crc.toString(16).toUpperCase().padStart(4, "0");
}

async function copiar(texto: string, dlg: HTMLElement): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(texto);
    return true;
  } catch {
    // sem permissão para a área de transferência: copia por um campo temporário, dentro da
    // janela, porque o resto da tela fica inativo enquanto ela está aberta
    const campo = document.createElement("textarea");
    campo.value = texto;
    campo.readOnly = true; // não abre o teclado
    campo.style.cssText = "position:fixed;opacity:0;-webkit-user-select:text;user-select:text";
    dlg.append(campo);
    campo.select();
    const ok = document.execCommand("copy");
    campo.remove();
    return ok;
  }
}

export function iniciarApoio(abrirJanela: (dlg: HTMLDialogElement) => void) {
  if (!APOIO.chave.trim()) return; // os botões já nascem escondidos no index.html
  const dlg = $<HTMLDialogElement>("apoio");
  const codigo = pixCopiaECola(APOIO);
  const qr = qrcode(0, "M");
  qr.addData(codigo);
  qr.make();
  $("apoioQr").innerHTML = qr.createSvgTag({ cellSize: 4, margin: 2, scalable: true });
  $("apoioChave").textContent = APOIO.chave;

  const ligarCopia = (id: string, texto: string, feito: string) => {
    const b = $(id);
    const normal = b.textContent;
    let volta = 0;
    b.addEventListener("click", async () => {
      b.textContent = (await copiar(texto, dlg)) ? feito : "Não consegui copiar";
      clearTimeout(volta);
      volta = window.setTimeout(() => { b.textContent = normal; }, 2000);
    });
  };
  ligarCopia("apoioCopiarChave", APOIO.chave, "Chave copiada ✓");
  ligarCopia("apoioCopiarCodigo", codigo, "Código copiado ✓");

  for (const id of ["abrirApoio", "sobreApoio"]) {
    $(id).hidden = false;
    $(id).addEventListener("click", () => abrirJanela(dlg));
  }
  $("apoioFechar").addEventListener("click", () => history.back());
}
