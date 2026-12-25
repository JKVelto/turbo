<p align="center"><img src="assets/turbo.png" width="84" alt=""></p>
<h1 align="center">Turbo</h1>
<p align="center">Projetos, Git, terminal e editor num programa só.<br>Nativo do Windows, feito em Rust, um arquivo de 7 MB.</p>
<p align="center"><a href="https://github.com/JKVelto/turbo/releases/latest"><b>Baixar para Windows</b></a> &nbsp;·&nbsp; <a href="#atalhos">Atalhos</a> &nbsp;·&nbsp; <a href="#english">English</a></p>

![Um projeto aberto: mudanças do Git à esquerda, editor em cima e terminal embaixo](docs/projeto.png)

O Turbo é para quem toca vários projetos ao mesmo tempo, vive no terminal e usa o Git o dia inteiro, mas só abre o código de vez em quando. A disposição da tela segue a do [Zed](https://zed.dev). O que ele faz a menos é de propósito: não tem autocompletar, extensões nem navegador por dentro.

## Garagem

Todos os projetos do computador numa lista só: ramo, mudanças por guardar, o que falta puxar e enviar, último commit. Um botão confere todos no GitHub, outro puxa todos de uma vez. Dali mesmo você clona, cria e publica projetos.

![A Garagem, com sete projetos e a situação de cada um](docs/garagem.png)

## Git

![Mudanças lado a lado, no tema claro](docs/mudancas.png)

- Fetch, Pull, Push, commit, ramos, stash, cópias de trabalho (worktrees) e histórico com o desenho dos ramos.
- Mudanças lado a lado, com a palavra trocada em destaque. Dá para escolher o que entra no commit por arquivo ou por trecho.
- Conflito se resolve no editor: fica com um lado, com o outro ou com os dois.
- Quando o Git recusa alguma coisa, o Turbo explica em português e oferece o botão que resolve.
- O que você descarta vai para a Lixeira do Windows, não some.

![Histórico com o desenho dos ramos e o que mudou em um commit](docs/historico.png)

## Terminal

PowerShell, Prompt de Comando, Git Bash e WSL, quantos você quiser em cada projeto. Entende cores, mouse e programas de tela cheia, e abre com Ctrl e clique os endereços e arquivos que aparecem no texto. Um print copiado e colado no terminal vira arquivo, e o caminho entra na linha, que é o que os agentes de código sabem abrir.

## Editor

Cores para mais de vinte linguagens, procurar e trocar no arquivo, procurar no projeto inteiro e marcas ao lado das linhas que mudaram. Tema claro, escuro ou o do Windows.

## Leve

| | |
|---|---|
| Tamanho | 7 MB, um arquivo, sem instalar mais nada junto |
| Abrir | cerca de 0,1 s |
| Memória com um projeto e um terminal | 14 MB |
| 200 mil linhas despejadas no terminal | 1,3 s, sem travar a tela |
| Parado | não gasta processador |

Medido na versão 1.1, num Ryzen 5 7600X com Windows 11. A tela é desenhada pelo próprio programa, sem placa de vídeo, e só no pedaço que mudou.

## Segurança

- Uma pasta que veio de fora (um .zip, um pen drive) pode trazer programas escondidos nos ajustes do Git. O Turbo mostra o projeto com eles desligados e, antes da primeira mudança, diz em português o que cada um faz e pergunta se você confia. Também não procura outro computador da rede por causa do que está escrito nela, o que entregaria o seu login do Windows.
- Colar várias linhas no terminal e abrir um arquivo que roda (`.bat`, `.exe` e parecidos) pedem o seu ok, mostrando tudo o que vai rodar.
- Letras invisíveis, um truque conhecido para esconder código ruim, aparecem como � no editor, nas mudanças, nos nomes de arquivo e nas perguntas.
- O que você digitou e não salvou volta na abertura seguinte, mesmo que falte luz ou o Windows reinicie. A mensagem do commit também.
- Uma vez por dia o Turbo olha a página de versões deste projeto. Se saiu uma nova, baixa, confere o resumo SHA-256, experimenta e deixa pronta para a próxima vez que você abrir.
- Cada versão é compilada pelo próprio GitHub e tem uma prova pública de origem: `gh attestation verify Turbo.exe --repo JKVelto/turbo`.

Achou uma falha? Veja como contar em [SECURITY.md](SECURITY.md).

## Instalar

1. Baixe o `Turbo.exe` na página de [versões](https://github.com/JKVelto/turbo/releases/latest) e guarde onde quiser.
2. Abra. Como o programa não tem assinatura paga, o Windows pode avisar que não o conhece: clique em **Mais informações** e em **Executar assim mesmo**.
3. Na primeira vez ele procura sozinho as pastas onde ficam os seus projetos. Se faltar alguma, acrescente em **Pastas de projetos**, no pé da Garagem.

Precisa do [Git para Windows](https://git-scm.com/download/win). Para clonar e publicar pelo menu, o Turbo usa o login do [GitHub CLI](https://cli.github.com) ou o que o Git já tem guardado. Foi feito para o Windows 10 (1809 ou mais novo) e o 11, e testado no 11.

Os ajustes ficam em `%APPDATA%\Turbo`. O Turbo não coleta nada: conversa só com os seus repositórios e, uma vez por dia, com a página de versões dele mesmo, sem mandar nenhum dado seu. Por padrão ele também confere as novidades do projeto aberto a cada 10 minutos. As duas coisas se desligam nos ajustes.

## Atalhos

| Tecla | O que faz |
|---|---|
| Ctrl+Shift+P ou F1 | Todos os comandos |
| Ctrl+P | Ir para um arquivo |
| Ctrl+Shift+H | Garagem |
| Ctrl+Tab, Ctrl+1 a 9 | Trocar de projeto |
| F5 | Fetch |
| Ctrl+Shift+↓ | Pull |
| Ctrl+Shift+↑ | Push |
| Ctrl+Enter | Commit (com Shift, commit e push) |
| Ctrl+Shift+D | Ver o que mudou |
| Ctrl+Shift+B | Trocar de ramo |
| Ctrl+J | Mostrar ou esconder o terminal |
| Ctrl+Shift+' | Novo terminal |
| Shift+Esc | Só o terminal, ou voltar ao normal |
| Ctrl+Shift+F | Procurar no projeto |
| Ctrl+Shift+X | Rodar um script do projeto |
| Ctrl+Shift+L | Mudar entre claro e escuro |

## Compilar

Com o [Rust](https://rustup.rs) e as ferramentas de C++ da Microsoft instalados:

```
cargo build --release
cargo test
```

O programa sai em `target\release\Turbo.exe`. A pasta `ferramentas` tem o que gera o ícone, as licenças e as fotos desta página: o Turbo roda sem janela seguindo um roteiro escrito (`Turbo.exe --roteiro arquivo.txt`), que também serve de teste de tela.

Quem quiser se achar no código pode começar por `src/app.rs` (o programa), `src/win.rs` (a janela), `src/ui.rs` e `src/gfx.rs` (os componentes e o desenho), `src/git.rs`, `src/term.rs`, `src/editor.rs` e `src/garage.rs`.

## Licença

[MIT](LICENSE). O Turbo usa o motor de terminal do [Alacritty](https://github.com/alacritty/alacritty), as letras [IBM Plex Sans](https://github.com/IBM/plex) e [Lilex](https://github.com/mishamyrt/Lilex), os ícones [Lucide](https://lucide.dev) e [Catppuccin](https://github.com/catppuccin/vscode-icons) e as cores One, do Atom. As licenças de tudo estão em [LICENCAS.txt](LICENCAS.txt).

## English

Turbo is a small native Windows app that puts your projects, Git, terminals and a simple text editor in one window. It is written in Rust, ships as a single 7 MB file, opens in about 0.1 s and uses around 14 MB of memory. There is no web view and no GPU requirement.

- **Garage**: every repository on your machine in one list, with branch, changes, commits to pull and push. Fetch or pull all of them at once.
- **Git**: fetch, pull, push, commit by file or by hunk, branches, stash, worktrees, history graph, side by side diffs and conflict resolution. It drives the Git you already have installed.
- **Terminal**: PowerShell, Command Prompt, Git Bash and WSL through ConPTY, on top of Alacritty's terminal engine.
- **Editor**: syntax colors, find and replace, search across the project. No autocomplete or extensions, on purpose.
- **Safe by default**: a received folder never runs the hooks, filters or commands hidden in its Git settings until you say you trust it. Unsaved text survives a crash. Updates are checked once a day against the published SHA-256 and can be turned off.

The interface is in Brazilian Portuguese. Download `Turbo.exe` from the [releases page](https://github.com/JKVelto/turbo/releases/latest), or build it with `cargo build --release`. Licensed under MIT.
