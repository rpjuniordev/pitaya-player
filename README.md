<p align="center"><img src="app-icon.png" width="128" alt="Ícone do Pitaya Player"></p>

# Pitaya Player

Aplicativo **Android** que toca, no ensaio ou ao vivo, as músicas preparadas no [Pitaya Editor](../../../pitaya-editor): faixas separadas, metrônomo e uma voz que avisa a próxima parte. É gratuito, de código aberto e todo em português.

> **Aviso de autoria:** Pitaya © 2026 Ronaldo Jr (rpjuniordev). A versão oficial e gratuita
> está só em **[github.com/rpjuniordev/pitaya-player](https://github.com/rpjuniordev/pitaya-player)**. Se te cobraram pelo Pitaya, você pagou por algo gratuito.

## O que ele faz

- Abre arquivos `.pitaya` e guarda as músicas no celular.
- Volume, solo e mudo em cada faixa, mais um volume geral.
- Metrônomo alinhado à música, com contagem inicial.
- Voz guia que anuncia a próxima parte e fala a contagem de entrada.
- Toque numa parte para ir direto a ela, ou volte e avance de 5 em 5 segundos.
- Pausa sozinho se o fone for desconectado e mantém a tela acesa.

## Telas

<p align="center">
  <img width="45%" src="docs/musica.png" alt="Música aberta no Pitaya Player: tempo, parte atual, próximas partes e volumes">
  &nbsp;&nbsp;
  <img width="45%" src="docs/mixer.png" alt="Volumes das faixas, do metrônomo e da voz guia">
</p>

## Instalar

1. No celular, abra a página de [downloads](../../releases/latest) e baixe o arquivo `.apk`.
2. Abra o arquivo baixado. O Android vai pedir para permitir a instalação por fora da loja: permita e continue.

Precisa de Android 7 ou mais novo.

## Usar

1. No Pitaya Editor, abra a música e clique em **Exportar .pitaya**.
2. Passe o arquivo para o celular.
3. No Player, toque em **Abrir arquivo .pitaya** e escolha o arquivo.

**Atenção:** as músicas ficam dentro do aplicativo. Desinstalar o Player apaga todas, então guarde os arquivos `.pitaya` no computador.

## Compilar

Precisa de [Node.js](https://nodejs.org), [Rust](https://rustup.rs) e dos [pré-requisitos do Tauri 2 para Android](https://tauri.app/start/prerequisites/#android).

```powershell
npm install
npm run tauri android build -- --apk
```

O `gerar-apk.ps1` é o script do autor: os caminhos são do PC dele, e a chave de assinatura não faz parte do código. Para usar o seu, troque os caminhos no começo do arquivo e crie a sua própria chave.

## Direitos autorais das músicas

Nenhuma música acompanha o Pitaya. Use apenas músicas que você tem o direito de usar.

## Apoie o Pitaya

O Pitaya é gratuito e sempre vai ser. Se ele te ajudou, você pode apoiar o desenvolvimento
com qualquer valor pelo Pix, no botão **Apoie o Pitaya** (no fim da lista de músicas) ou na tela
**Sobre**. É voluntário e não libera nenhuma função extra: é só um obrigado.

## Licença

[MIT](LICENSE), por Rpjunior. Os projetos usados estão em [CREDITOS.md](CREDITOS.md).

Vozes guia: Rpjunior. Os áudios (`src-tauri/vozes`) ficam fora da licença MIT do código.
