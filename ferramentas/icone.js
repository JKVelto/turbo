// Desenha o ícone do programa em todos os tamanhos que o Windows usa e grava assets/turbo.ico e assets/turbo.png.
// Uso: node ferramentas/icone.js [folha-de-prova.png]
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');

const PAPAIA = [255, 106, 43];
const CARVAO = [22, 24, 29];

// O "T" com rastro, em pontos de um quadro de 100 por 100.
const MARCA = [
  [[34, 25], [84, 25], [78.5, 41.5], [28.5, 41.5]],
  [[52.5, 41.5], [70, 41.5], [57.6, 79], [40, 79]],
  [[22.5, 48.5], [45, 48.5], [42.3, 56.5], [19.8, 56.5]],
  [[17, 63.5], [40, 63.5], [37.3, 71.5], [14.3, 71.5]],
];
// De perto de 16 pontos o rastro fino vira borrão: menos riscos, mais grossos.
const MIUDA = [
  [[31, 19], [91, 19], [84.5, 40], [24.5, 40]],
  [[51, 40], [73, 40], [60, 82], [38, 82]],
  [[15, 52], [41, 52], [37, 66], [11, 66]],
];

const dentro = (p, x, y) => {
  let on = false;
  for (let i = 0, j = p.length - 1; i < p.length; j = i++) {
    const [xi, yi] = p[i];
    const [xj, yj] = p[j];
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) on = !on;
  }
  return on;
};

// Quadrado de cantos redondos, com a curva contínua dos ícones do Windows.
const caixa = (x, y, r) => {
  const dx = Math.max(r - x, x - (100 - r), 0);
  const dy = Math.max(r - y, y - (100 - r), 0);
  return x >= 0 && y >= 0 && x <= 100 && y <= 100 && (dx / r) ** 2.4 + (dy / r) ** 2.4 <= 1;
};

function desenhar(n) {
  const px = Buffer.alloc(n * n * 4);
  const marca = n <= 24 ? MIUDA : MARCA;
  const canto = n <= 24 ? 18 : 22;
  const s = n >= 128 ? 4 : 8;
  for (let y = 0; y < n; y++) {
    for (let x = 0; x < n; x++) {
      let fundo = 0;
      let letra = 0;
      for (let k = 0; k < s * s; k++) {
        const u = ((x + ((k % s) + 0.5) / s) / n) * 100;
        const v = ((y + (Math.floor(k / s) + 0.5) / s) / n) * 100;
        if (!caixa(u, v, canto)) continue;
        fundo++;
        if (marca.some((p) => dentro(p, u, v))) letra++;
      }
      const i = (y * n + x) * 4;
      if (!fundo) continue;
      const t = letra / fundo;
      for (let c = 0; c < 3; c++) px[i + c] = Math.round(PAPAIA[c] * (1 - t) + CARVAO[c] * t);
      px[i + 3] = Math.round((fundo / (s * s)) * 255);
    }
  }
  return px;
}

function crc(b) {
  let c = ~0;
  for (const x of b) {
    c ^= x;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
  }
  return ~c >>> 0;
}

function png(w, h, rgba) {
  const parte = (nome, d) => {
    const b = Buffer.concat([Buffer.from(nome), d]);
    const len = Buffer.alloc(4);
    len.writeUInt32BE(d.length);
    const fim = Buffer.alloc(4);
    fim.writeUInt32BE(crc(b));
    return Buffer.concat([len, b, fim]);
  };
  const cab = Buffer.alloc(13);
  cab.writeUInt32BE(w, 0);
  cab.writeUInt32BE(h, 4);
  cab.set([8, 6, 0, 0, 0], 8);
  const linhas = Buffer.alloc(h * (w * 4 + 1));
  for (let y = 0; y < h; y++) rgba.copy(linhas, y * (w * 4 + 1) + 1, y * w * 4, (y + 1) * w * 4);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), parte('IHDR', cab), parte('IDAT', zlib.deflateSync(linhas, { level: 9 })), parte('IEND', Buffer.alloc(0))]);
}

// Dentro do .ico, os tamanhos pequenos vão no formato antigo, que toda parte do Windows entende.
function antigo(n, rgba) {
  const mascara = Math.ceil(n / 32) * 4 * n;
  const b = Buffer.alloc(40 + n * n * 4 + mascara);
  b.writeUInt32LE(40, 0);
  b.writeInt32LE(n, 4);
  b.writeInt32LE(n * 2, 8);
  b.writeUInt16LE(1, 12);
  b.writeUInt16LE(32, 14);
  b.writeUInt32LE(n * n * 4 + mascara, 20);
  for (let y = 0; y < n; y++) {
    for (let x = 0; x < n; x++) {
      const de = (y * n + x) * 4;
      const para = 40 + ((n - 1 - y) * n + x) * 4;
      b.set([rgba[de + 2], rgba[de + 1], rgba[de], rgba[de + 3]], para);
    }
  }
  return b;
}

const tamanhos = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
const desenhos = tamanhos.map((n) => [n, desenhar(n)]);
const corpos = desenhos.map(([n, p]) => (n >= 96 ? png(n, n, p) : antigo(n, p)));
const cab = Buffer.alloc(6 + 16 * tamanhos.length);
cab.writeUInt16LE(1, 2);
cab.writeUInt16LE(tamanhos.length, 4);
let onde = cab.length;
tamanhos.forEach((n, i) => {
  const o = 6 + i * 16;
  cab.set([n % 256, n % 256, 0, 0], o);
  cab.writeUInt16LE(1, o + 4);
  cab.writeUInt16LE(32, o + 6);
  cab.writeUInt32LE(corpos[i].length, o + 8);
  cab.writeUInt32LE(onde, o + 12);
  onde += corpos[i].length;
});
fs.writeFileSync(path.join(__dirname, '../assets/turbo.ico'), Buffer.concat([cab, ...corpos]));
fs.writeFileSync(path.join(__dirname, '../assets/turbo.png'), png(256, 256, desenhos.at(-1)[1]));

// Folha de prova: todos os tamanhos sobre fundo escuro e claro, e os pequenos ampliados.
if (process.argv[2]) {
  const [w, h] = [1180, 760];
  const f = Buffer.alloc(w * h * 4, 255);
  const cor = (y) => (y < h / 2 ? [32, 32, 32] : [243, 243, 243]);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) f.set(cor(y), (y * w + x) * 4);
  const colar = (n, p, x0, y0, k) => {
    for (let y = 0; y < n * k; y++) {
      for (let x = 0; x < n * k; x++) {
        const de = (Math.floor(y / k) * n + Math.floor(x / k)) * 4;
        const para = ((y0 + y) * w + x0 + x) * 4;
        for (let c = 0; c < 3; c++) f[para + c] = Math.round((p[de + c] * p[de + 3] + f[para + c] * (255 - p[de + 3])) / 255);
      }
    }
  };
  for (const y of [16, h / 2 + 16]) {
    let x = 16;
    for (const [n, p] of desenhos.filter((d) => d[0] !== 96)) {
      colar(n, p, x, y, 1);
      x += n + 18;
    }
    let z = 16;
    for (const [n, p] of desenhos.filter((d) => [16, 20, 24, 32].includes(d[0]))) {
      const k = n <= 20 ? 8 : 6;
      if (y + 150 + n * k < h) colar(n, p, z, y + 150, k);
      z += n * k + 24;
    }
  }
  fs.writeFileSync(process.argv[2], png(w, h, f));
}
