<div align="center">

# 🎵 Harmony Desktop Streamer

**Transmissão de tela e áudio em tempo real (720p/1080p 60 FPS) para amigos via WebRTC P2P e Cloudflare Tunnel.**

[![Release](https://img.shields.io/github/v/release/jhonatacbarros/harmony?color=indigo&label=Release)](https://github.com/jhonatacbarros/harmony/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows-blue.svg)](https://github.com/jhonatacbarros/harmony)
[![Built with Tauri](https://img.shields.io/badge/Built%20with-Tauri%20v2-24C8D8.svg)](https://tauri.app/)
[![License](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

[Download do Executável (.exe)](#-download) • [Como Funciona](#-como-funciona) • [Como Rodar](#-desenvolvimento) • [Especificações Técnicas](#-especificações-técnicas)

</div>

---

## 💡 Por que o Harmony?

Com bloqueios ou limitações em plataformas de voz e vídeo convencionais, o **Harmony** foi criado para ser uma solução **100% gratuita, privada, simples e de latência ultrabaixa (< 150ms)**. 

Seus amigos não precisam criar conta nem instalar nenhum aplicativo: **eles apenas abrem um link no navegador (Chrome, Edge, Firefox, Safari ou Celular) e assistem à sua gameplay ou filme ao vivo**.

---

## ✨ Principais Recursos

- ⚡ **Latência Ultra Baixa (< 150ms):** Usa WebRTC P2P direto (o vídeo vai da sua placa de rede direto para o navegador do seu amigo).
- 🎮 **Feito para Jogos (60 FPS):** Suporte nativo a 720p e 1080p a 60 quadros por segundo com aceleração por hardware (GPU/NVENC).
- 🔊 **Áudio do Jogo + Microfone:** Transmita o som do jogo e fale no microfone simultaneamente.
- 🌐 **Cloudflare Quick Tunnel Integrado:** Gera automaticamente um link público HTTPS (`https://*.trycloudflare.com`) sem precisar abrir portas no roteador (CGNAT) nem pagar por servidores.
- 🔒 **Proteção por PIN Opcional:** Defina uma senha de 4 a 8 dígitos para que apenas pessoas autorizadas entrem na sala.
- ⏸️ **Pausar e Retomar ao Vivo:** Pause a transmissão a qualquer momento sem desconectar seus amigos da sala.
- 💻 **Executável Leve:** Construído em Rust + Tauri v2, consumindo pouquíssima memória RAM e CPU.

---

## 📥 Download

Você pode baixar a versão mais recente pronta para Windows (`.exe` ou `.msi`) na página de **[Releases](https://github.com/jhonatacbarros/harmony/releases)**.

---

## ☁️ Configuração do Cloudflare (antes do primeiro uso)

Antes de usar o Harmony, configure o túnel do Cloudflare na sua máquina:

1. **Crie uma conta no Cloudflare:** acesse [https://www.cloudflare.com/pt-br/](https://www.cloudflare.com/pt-br/) e cadastre-se (o plano gratuito é suficiente).
2. **Crie um Tunnel:** no painel do Cloudflare, vá em **Zero Trust → Networks → Tunnels** e clique em **Create a tunnel**. Escolha o tipo **Cloudflared** e dê um nome ao túnel (ex.: `harmony`).
3. **Copie o script de instalação do serviço:** na tela de instalação do conector, selecione o sistema **Windows** e copie o comando exibido. Ele tem este formato:
   ```powershell
   cloudflared.exe service install <SEU_TOKEN>
   ```
4. **Execute o script na sua máquina:** abra o **PowerShell como Administrador** e cole o comando copiado. Isso instala e inicia o serviço do túnel no Windows. Volte ao painel e confirme que o conector aparece como **Connected**.
5. **Pronto!** Com o serviço do túnel rodando, siga os passos abaixo para usar o Harmony.

> ⚠️ O token do túnel é secreto: não compartilhe o comando copiado com ninguém.

---

## 🎮 Como Usar

1. Baixe e abra o **Harmony**.
2. Escolha a resolução desejada (**720p 60 FPS** é o recomendado para melhor estabilidade e desempenho em jogos).
3. Ative as chaves **"Som do Jogo"** e **"Ativar Cloudflare Quick Tunnel"**.
4. *(Opcional)* Defina um **PIN de Acesso**.
5. Clique no botão **"Iniciar Transmissão de Tela"**.
6. Na janela do Windows que abrir, escolha a tela ou a janela do jogo. O áudio é capturado pelo Harmony (veja abaixo), não pelo pop-up.
7. Copie o **Link Público (Cloudflare)** gerado e envie para seus amigos!

---

## 🎧 Como Evitar que Amigos no Discord se Ouçam na Stream

Quando você está em call no Discord com os mesmos amigos que estão assistindo à stream, capturar o áudio do sistema inteiro manda a voz deles de volta. O Harmony resolve isso igual ao Discord, com a captura de áudio por processo do Windows (WASAPI Process Loopback, Windows 10 2004+):

1. **Fontes Silenciadas (padrão: Discord):** transmite todo o som do PC **exceto os apps marcados**. O Discord já vem marcado para evitar eco; marque também outros apps que você quer ouvir mas não transmitir (Spotify, navegador etc.). Abra o Discord antes de iniciar a transmissão e não assista à própria live com som no mesmo PC (o som dela voltaria para a transmissão).
   - Com **uma** fonte silenciada, o Windows a exclui direto da captura. Com **várias**, o Harmony captura cada app que está tocando som e mistura tudo, menos os silenciados (os sons do próprio Windows, como notificações, ficam de fora nesse modo).
2. **App alvo:** escolha o jogo na lista e só o som dele vai para a live.

Usando microfone na live? Use fone de ouvido, senão o mic capta o jogo e a call pela caixa de som.

---

## 🏗️ Arquitetura

```
[Seu Computador (Host)]
  │
  ├── 🖥️ Captura de Tela + Áudio (WebView2 Media Engine)
  ├── 🦀 Servidor Local Rust (Axum) ──> Serve o Player Web
  ├── ☁️ Cloudflare Tunnel ───────────> Gera Link HTTPS Público
  │
  └── 📡 Vídeo 1080p/720p 60FPS Direto (WebRTC P2P via STUN)
       │
       ├───> [Amigo 1 (Chrome)]
       └───> [Amigo 2 (Edge/Celular)]
```

---

## 🛠️ Desenvolvimento

Se você deseja compilar ou modificar o código-fonte:

### Pré-requisitos
- [Node.js](https://nodejs.org/) (v18+)
- [Rust & Cargo](https://rustup.rs/)
- [Cloudflare Tunnel CLI (`cloudflared`)](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/) no PATH do sistema.

### Passo a Passo

```bash
# 1. Clone o repositório
git clone https://github.com/jhonatacbarros/harmony.git
cd harmony

# 2. Instale as dependências
npm install

# 3. Execute em modo de desenvolvimento
npm run tauri dev

# 4. Compile o executável (.exe) de produção
npm run tauri build
```

---

## 📄 Licença

Distribuído sob a licença MIT. Veja `LICENSE` para mais detalhes.
