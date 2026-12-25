# Segurança

Achou uma falha que pode prejudicar quem usa o Turbo? Conte em particular, sem abrir uma issue: na aba **Security** deste repositório, botão **Report a vulnerability** ([link direto](https://github.com/JKVelto/turbo/security/advisories/new)). Diga a versão, o passo a passo e o que acontece.

Só a versão mais nova recebe conserto. Quem deixa a atualização automática ligada já está nela.

## O que conta como falha

- Abrir, olhar ou listar uma pasta faz rodar um programa que veio com ela, ou procura outro computador da rede por causa de algo escrito nela.
- Um nome de arquivo, um texto no terminal ou o conteúdo de um projeto roda alguma coisa sem um clique que diga isso.
- Ao mostrar o que vai rodar ou o que mudou, o Turbo esconde, corta ou inverte uma parte.
- A atualização automática instala algo que não é o `Turbo.exe` publicado neste repositório.
- O programa perde texto da pessoa: salvo, não salvo ou guardado no Git.

Rodar um programa depois que a pessoa respondeu que confia no projeto é o esperado, não uma falha.

## Conferir o arquivo que você baixou

Cada versão é compilada pelo próprio GitHub, a partir do código deste repositório, com uma prova pública de origem:

```
gh attestation verify Turbo.exe --repo JKVelto/turbo
```

---

*In English: please report vulnerabilities privately through the **Security** tab, **Report a vulnerability**. Only the latest version is supported.*
