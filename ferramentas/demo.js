// Monta projetos de mentira para testar e fotografar o Turbo. Uso: node demo.js <pasta>
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');
const base = process.argv[2];
if (!base || !/turbo-demo/.test(base)) throw 'diga a pasta (precisa ter turbo-demo no nome)';
fs.rmSync(base, { recursive: true, force: true });
const P = path.join(base, 'Projetos');
const R = path.join(base, 'remotos');
fs.mkdirSync(P, { recursive: true });
fs.mkdirSync(R, { recursive: true });
const now = Math.floor(Date.now() / 1000);
const people = { ana: ['Ana Souza', 'ana@exemplo.com'], bruno: ['Bruno Lima', 'bruno@exemplo.com'], carla: ['Carla Dias', 'carla@exemplo.com'] };
function git(dir, args, who, ago) {
  const env = { ...process.env, GIT_CONFIG_GLOBAL: 'NUL', GIT_CONFIG_SYSTEM: 'NUL' };
  if (who) {
    const [n, e] = people[who];
    const d = `${now - (ago || 0)} -0300`;
    Object.assign(env, { GIT_AUTHOR_NAME: n, GIT_AUTHOR_EMAIL: e, GIT_COMMITTER_NAME: n, GIT_COMMITTER_EMAIL: e, GIT_AUTHOR_DATE: d, GIT_COMMITTER_DATE: d });
  }
  return execFileSync('git', args, { cwd: dir, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
}
const H = 3600, D = 86400;
function put(dir, files) {
  for (const [f, t] of Object.entries(files)) {
    const p = path.join(dir, f);
    if (t === null) { fs.rmSync(p, { force: true }); continue; }
    fs.mkdirSync(path.dirname(p), { recursive: true });
    fs.writeFileSync(p, t);
  }
}
function commit(dir, who, ago, msg, files) {
  if (files) put(dir, files);
  git(dir, ['add', '-A']);
  git(dir, ['commit', '-q', '--allow-empty', '-m', msg], who, ago);
}
function start(name) {
  const d = path.join(P, name);
  fs.mkdirSync(d, { recursive: true });
  git(d, ['init', '-q', '-b', 'main']);
  git(d, ['config', 'user.name', 'Ana Souza']);
  git(d, ['config', 'user.email', 'ana@exemplo.com']);
  git(d, ['config', 'core.autocrlf', 'false']);
  return d;
}
function online(d, name) {
  const r = path.join(R, name + '.git');
  git(R, ['init', '-q', '--bare', '-b', 'main', name + '.git']);
  git(d, ['remote', 'add', 'origin', r]);
  git(d, ['push', '-q', '-u', 'origin', 'main']);
  return r;
}

// ---- o projeto principal ----
const loja = start('loja-virtual');
const frete = `import type { Endereco, Pacote } from "./tipos";

/** Peso que a transportadora cobra: o maior entre o real e o cubado. */
export function pesoCobrado(p: Pacote): number {
  const cubado = (p.altura * p.largura * p.comprimento) / 6000;
  return Math.max(p.peso, cubado);
}

const FAIXAS = [
  { ate: 1, valor: 18.9 },
  { ate: 5, valor: 27.5 },
  { ate: 10, valor: 41.0 },
];

export function calcularFrete(pacotes: Pacote[], destino: Endereco): number {
  const peso = pacotes.reduce((t, p) => t + pesoCobrado(p), 0);
  const faixa = FAIXAS.find((f) => peso <= f.ate);
  const valor = faixa ? faixa.valor : 41.0 + (peso - 10) * 3.2;
  return destino.capital ? valor : valor * 1.15;
}
`;
const carrinho = `import { calcularFrete } from "./frete";
import type { Endereco, Item } from "./tipos";

export class Carrinho {
  private itens: Item[] = [];

  adicionar(item: Item) {
    const igual = this.itens.find((i) => i.codigo === item.codigo);
    if (igual) {
      igual.quantidade += item.quantidade;
      return;
    }
    this.itens.push(item);
  }

  get subtotal(): number {
    return this.itens.reduce((t, i) => t + i.preco * i.quantidade, 0);
  }

  total(destino: Endereco): number {
    const frete = calcularFrete(this.itens.map((i) => i.pacote), destino);
    return this.subtotal + frete;
  }
}
`;
commit(loja, 'ana', 41 * D, 'Começo do projeto', {
  'README.md': '# Loja virtual\n\nVitrine, carrinho e pedidos.\n\n```bash\nnpm install\nnpm run dev\n```\n',
  'package.json': JSON.stringify({ name: 'loja-virtual', private: true, version: '1.4.0', scripts: { dev: 'vite', build: 'vite build', test: 'vitest run', lint: 'eslint src' }, dependencies: { react: '^19.0.0' } }, null, 2) + '\n',
  '.gitignore': 'node_modules\ndist\n.env\n',
  'index.html': '<!doctype html>\n<html lang="pt-BR">\n  <body><div id="app"></div></body>\n</html>\n',
  'src/tipos.ts': 'export interface Pacote {\n  peso: number;\n  altura: number;\n  largura: number;\n  comprimento: number;\n}\n\nexport interface Endereco {\n  cep: string;\n  cidade: string;\n  capital: boolean;\n}\n\nexport interface Item {\n  codigo: string;\n  nome: string;\n  preco: number;\n  quantidade: number;\n  pacote: Pacote;\n}\n',
});
commit(loja, 'bruno', 38 * D, 'Carrinho soma itens iguais', { 'src/carrinho.ts': carrinho });
commit(loja, 'ana', 33 * D, 'Cálculo do frete por faixa de peso', { 'src/frete.ts': frete });
commit(loja, 'carla', 30 * D, 'Estilos da vitrine', { 'src/estilos.css': ':root {\n  --verde: #1f7a4d;\n  --papel: #ffffff;\n}\n\n.vitrine {\n  display: grid;\n  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));\n  gap: 16px;\n}\n\n.preco {\n  color: var(--verde);\n  font-weight: 600;\n}\n' });
git(loja, ['tag', 'v1.3.0']);
git(loja, ['switch', '-q', '-c', 'busca-produtos']);
commit(loja, 'carla', 26 * D, 'Busca por nome e código', { 'src/busca.ts': 'import type { Item } from "./tipos";\n\nexport function buscar(itens: Item[], texto: string): Item[] {\n  const t = texto.trim().toLowerCase();\n  return itens.filter((i) => i.nome.toLowerCase().includes(t) || i.codigo === t);\n}\n' });
commit(loja, 'carla', 25 * D, 'Busca ignora acentos', { 'src/busca.ts': 'import type { Item } from "./tipos";\n\nconst limpar = (s: string) =>\n  s.normalize("NFD").replace(/\\p{M}/gu, "").toLowerCase().trim();\n\nexport function buscar(itens: Item[], texto: string): Item[] {\n  const t = limpar(texto);\n  return itens.filter((i) => limpar(i.nome).includes(t) || i.codigo === t);\n}\n' });
git(loja, ['switch', '-q', 'main']);
commit(loja, 'bruno', 24 * D, 'Pedido mostra o prazo de entrega', { 'src/pedidos/prazo.ts': 'export function prazo(dias: number): string {\n  return dias === 1 ? "chega amanhã" : `chega em ${dias} dias`;\n}\n' });
git(loja, ['merge', '-q', '--no-ff', '-m', 'Junta a busca de produtos', 'busca-produtos'], 'ana', 23 * D);
git(loja, ['branch', '-q', '-d', 'busca-produtos']);
for (const [who, d, msg, f] of [
  ['bruno', 18, 'Lista de pedidos com paginação', { 'src/pedidos/lista.tsx': 'import { prazo } from "./prazo";\n\nexport function Lista({ pedidos }: { pedidos: { id: string; dias: number }[] }) {\n  return (\n    <ul>\n      {pedidos.map((p) => (\n        <li key={p.id}>\n          Pedido {p.id}, {prazo(p.dias)}\n        </li>\n      ))}\n    </ul>\n  );\n}\n' }],
  ['ana', 15, 'Corrige arredondamento do total', { 'src/dinheiro.ts': 'export const reais = (v: number) =>\n  v.toLocaleString("pt-BR", { style: "currency", currency: "BRL" });\n' }],
  ['carla', 12, 'Vitrine carrega imagens sob demanda', { 'src/vitrine.tsx': 'import { reais } from "./dinheiro";\nimport type { Item } from "./tipos";\n\nexport function Vitrine({ itens }: { itens: Item[] }) {\n  return (\n    <div className="vitrine">\n      {itens.map((i) => (\n        <article key={i.codigo}>\n          <img src={`/fotos/${i.codigo}.webp`} loading="lazy" alt={i.nome} />\n          <h3>{i.nome}</h3>\n          <p className="preco">{reais(i.preco)}</p>\n        </article>\n      ))}\n    </div>\n  );\n}\n' }],
  ['ana', 9, 'Testes do frete', { 'src/frete.test.ts': 'import { expect, test } from "vitest";\nimport { calcularFrete } from "./frete";\n\ntest("pacote leve para capital", () => {\n  const p = { peso: 0.5, altura: 10, largura: 10, comprimento: 10 };\n  expect(calcularFrete([p], { cep: "01000-000", cidade: "São Paulo", capital: true })).toBe(18.9);\n});\n' }],
]) commit(loja, who, d * D, msg, f);
git(loja, ['tag', 'v1.4.0']);
const rloja = online(loja, 'loja-virtual');
git(loja, ['push', '-q', 'origin', '--tags']);
git(loja, ['branch', 'pagamento-pix']);
git(loja, ['branch', 'nova-vitrine-com-filtros-por-categoria-e-preco']);
git(loja, ['push', '-q', 'origin', 'pagamento-pix']);

// Outra pessoa enviou commits depois.
const colega = path.join(base, 'colega');
git(base, ['clone', '-q', rloja, 'colega']);
git(colega, ['config', 'core.autocrlf', 'false']);
commit(colega, 'bruno', 7 * H, 'Cupom de desconto no carrinho', { 'src/cupom.ts': 'export const aplicar = (total: number, porcento: number) => total * (1 - porcento / 100);\n' });
commit(colega, 'carla', 5 * H, 'Selo de frete grátis na vitrine', { 'src/selo.tsx': 'export const Selo = () => <span className="selo">Frete grátis</span>;\n' });
commit(colega, 'bruno', 3 * H, 'Avisa quando o produto está acabando', { 'src/estoque.ts': 'export const acabando = (n: number) => n > 0 && n <= 3;\n' });
git(colega, ['push', '-q']);
git(colega, ['switch', '-q', '-c', 'relatorio-de-vendas']);
commit(colega, 'carla', 2 * H, 'Relatório de vendas por dia', { 'src/relatorio.ts': 'export {};\n' });
git(colega, ['push', '-q', '-u', 'origin', 'relatorio-de-vendas']);
git(loja, ['fetch', '-q']);

// Trabalho em andamento aqui.
commit(loja, 'ana', 50 * 60, 'Desconto para retirada na loja', { 'src/retirada.ts': 'export const DESCONTO_RETIRADA = 0.05;\n' });
put(loja, { 'src/rascunho.ts': 'export const teste = true;\n' });
git(loja, ['add', '-A']);
git(loja, ['stash', 'push', '-q', '-m', 'ideia do frete por bairro'], 'ana', 5 * H);
put(loja, {
  'src/frete.ts': frete
    .replace('/** Peso que a transportadora cobra: o maior entre o real e o cubado. */', '/** Peso cobrado pela transportadora: o maior entre o real e o cubado. */')
    .replace('  { ate: 10, valor: 41.0 },\n', '  { ate: 10, valor: 41.0 },\n  { ate: 20, valor: 63.8 },\n')
    .replace('  const valor = faixa ? faixa.valor : 41.0 + (peso - 10) * 3.2;\n  return destino.capital ? valor : valor * 1.15;', '  const valor = faixa ? faixa.valor : 63.8 + (peso - 20) * 2.9;\n  if (destino.retirada) {\n    return 0;\n  }\n  return destino.capital ? valor : valor * 1.12;'),
  'src/tipos.ts': fs.readFileSync(path.join(loja, 'src/tipos.ts'), 'utf8').replace('  capital: boolean;\n', '  capital: boolean;\n  retirada?: boolean;\n'),
  'src/pedidos/retirada.tsx': 'import { DESCONTO_RETIRADA } from "../retirada";\n\nexport function AvisoRetirada() {\n  return <p>Retire na loja e ganhe {DESCONTO_RETIRADA * 100}% de desconto.</p>;\n}\n',
  'docs/configuração do frete.md': '# Configuração do frete\n\nTabela por faixa de peso, atualizada todo mês.\n',
  'src/estilos.css': fs.readFileSync(path.join(loja, 'src/estilos.css'), 'utf8').replace('--verde: #1f7a4d;', '--verde: #18794e;') + '\n.aviso {\n  padding: 12px 16px;\n  border-radius: 6px;\n}\n',
});
fs.rmSync(path.join(loja, 'src/pedidos/prazo.ts'));
git(loja, ['add', 'src/frete.ts', 'src/tipos.ts']);

// ---- os outros ----
const simples = [
  ['site-institucional', 'carla', 2 * D, 'Página de contato com mapa', 0, 0, true],
  ['api-pedidos', 'bruno', 6 * H, 'Fila de notas fiscais tenta de novo quando falha', 2, 0, true],
  ['app-entregas', 'ana', 3 * D, 'Entregador assina na tela', 0, 2, true],
  ['painel-financeiro', 'ana', 11 * D, 'Gráfico de contas a receber', 5, 0, true],
  ['automacao-planilhas', 'bruno', 47 * D, 'Importa planilha com acento no nome', 0, 0, true],
  ['estudos-rust', 'ana', 80 * D, 'Exercícios do capítulo 8', 0, 0, false],
];
for (const [name, who, ago, msg, behind, ahead, net] of simples) {
  const d = start(name);
  commit(d, who, ago + 9 * D, 'Começo do projeto', { 'README.md': `# ${name}\n` });
  commit(d, who, ago + 2 * D, 'Organiza as pastas', { 'src/index.ts': 'export {};\n' });
  commit(d, who, ago, msg, { 'src/app.ts': 'export const pronto = true;\n' });
  if (!net) continue;
  const r = online(d, name);
  if (behind) {
    const o = path.join(base, 'c-' + name);
    git(base, ['clone', '-q', r, 'c-' + name]);
    for (let i = 0; i < behind; i++) commit(o, 'carla', (behind - i) * H, `Ajuste ${i + 1} feito pela Carla`, { [`src/ajuste${i}.ts`]: `export const a = ${i};\n` });
    git(o, ['push', '-q']);
    git(d, ['fetch', '-q']);
  }
  for (let i = 0; i < ahead; i++) commit(d, 'ana', (ahead - i) * 40 * 60, `Melhora a tela de rota (${i + 1})`, { [`src/rota${i}.ts`]: 'export {};\n' });
}
put(path.join(P, 'app-entregas'), { 'src/mapa.ts': 'export const zoom = 14;\n' });
put(path.join(P, 'automacao-planilhas'), { 'src/app.ts': 'export const pronto = false;\n', 'planilhas/março.csv': 'a;b\n1;2\n' });
git(path.join(P, 'app-entregas'), ['switch', '-q', '-c', 'assinatura-offline']);
git(loja, ['worktree', 'add', '-q', '-b', 'conserta-cupom', path.join(P, 'loja-virtual-conserta-cupom')]);
fs.mkdirSync(path.join(P, 'fotos do cliente'), { recursive: true });
fs.mkdirSync(path.join(P, 'anotações'), { recursive: true });
console.log('pronto em ' + P);
