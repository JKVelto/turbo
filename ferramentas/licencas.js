// Junta num arquivo só as licenças de tudo o que vai dentro do Turbo.exe e grava LICENCAS.txt.
// Rode depois de mexer nas dependências. Uso: node ferramentas/licencas.js
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');
const raiz = path.join(__dirname, '..');
const cargo = (...a) => execFileSync('cargo', a, { cwd: raiz, encoding: 'utf8', maxBuffer: 1 << 28 });
const alvo = 'x86_64-pc-windows-msvc';

const lista = cargo('tree', '--locked', '-e', 'normal,no-proc-macro', '--prefix', 'none', '--target', alvo, '-f', '{p}');
const usados = new Set(lista.split('\n').map((l) => l.trim().split(' ')).filter((p) => p.length > 1).map(([n, v]) => n + ' ' + v.slice(1)));
const pacotes = JSON.parse(cargo('metadata', '--locked', '--format-version', '1', '--filter-platform', alvo)).packages;

const grupos = new Map();
const por = (texto, nome) => {
  const chave = texto.replace(/\s+/g, ' ').trim();
  if (!grupos.has(chave)) grupos.set(chave, { texto: texto.replace(/\r\n/g, '\n').trim(), nomes: [] });
  grupos.get(chave).nomes.push(nome);
};
const semTexto = [];
for (const p of pacotes) {
  const nome = p.name + ' ' + p.version;
  if (p.name === 'turbo' || !usados.has(nome)) continue;
  const pasta = path.dirname(p.manifest_path);
  const textos = fs.readdirSync(pasta).filter((f) => /^(licen[sc]e|copying|notice|unlicense)/i.test(f) && fs.statSync(path.join(pasta, f)).isFile());
  // Com mais de uma à escolha, a MIT basta.
  const mit = textos.filter((f) => /mit/i.test(f));
  const fica = mit.length ? mit : textos;
  if (!fica.length) semTexto.push(`${nome} (${p.license}): ${p.repository || p.homepage || ''}`);
  for (const f of fica) por(fs.readFileSync(path.join(pasta, f), 'utf8'), `${nome} (${p.license})`);
}

const risco = '='.repeat(78);
const parte = (nome, texto) => `${risco}\n${nome}\n${risco}\n\n${texto}\n`;
const ler = (f) => fs.readFileSync(path.join(raiz, f), 'utf8').replace(/\r\n/g, '\n').trim();
const mit = (dono) => ler('LICENSE').replace(/^Copyright.*$/m, dono);
const saida = [
  'O Turbo é código aberto com licença MIT. Dentro dele vai também o trabalho das pessoas abaixo,\ncada um com a sua licença.\n',
  parte('Letras IBM Plex Sans', ler('assets/fontes/LICENCA-IBM-Plex-Sans.txt')),
  parte('Letras Lilex', ler('assets/fontes/LICENCA-Lilex.txt')),
  parte('Ícones Lucide', ler('assets/icones/LICENCA-Lucide.txt')),
  parte('Ícones de arquivos Catppuccin', ler('assets/arquivos/LICENCA-Catppuccin.txt')),
  parte('Cores One Dark e One Light, do Atom', mit('Copyright (c) 2016 GitHub Inc.')),
  parte('Conta de mistura das letras com o fundo, do Windows Terminal', mit('Copyright (c) Microsoft Corporation. All rights reserved.')),
  ...[...grupos.values()].sort((a, b) => a.nomes[0].localeCompare(b.nomes[0])).map((g) => parte(g.nomes.sort().join('\n'), g.texto)),
];
if (semTexto.length) saida.push(parte('Sem o texto da licença no pacote', semTexto.join('\n')));
fs.writeFileSync(path.join(raiz, 'LICENCAS.txt'), saida.join('\n'));
console.log(`${usados.size - 1} pacotes, ${grupos.size} textos diferentes, ${Math.round(saida.join('\n').length / 1024)} KB`);
if (semTexto.length) console.log('sem texto no pacote:\n  ' + semTexto.join('\n  '));
