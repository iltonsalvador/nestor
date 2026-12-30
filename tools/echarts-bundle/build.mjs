import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';
import * as esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..', '..');
const vendorDir = path.join(repoRoot, 'crates', 'dashboard', 'assets', 'vendor');
fs.mkdirSync(vendorDir, { recursive: true });

const echartsPkgPath = path.join(__dirname, 'node_modules', 'echarts', 'package.json');
const echartsPkg = JSON.parse(fs.readFileSync(echartsPkgPath, 'utf8'));
const echartsVersion = echartsPkg.version;
const echartsLicense = fs.readFileSync(
  path.join(__dirname, 'node_modules', 'echarts', 'LICENSE'),
  'utf8'
);
const echartsNoticePath = path.join(__dirname, 'node_modules', 'echarts', 'NOTICE');
const echartsNotice = fs.existsSync(echartsNoticePath)
  ? fs.readFileSync(echartsNoticePath, 'utf8')
  : '';

const banner = `/*! Apache ECharts ${echartsVersion} (modular bundle) | Licensed under Apache-2.0 | https://echarts.apache.org */`;

const result = await esbuild.build({
  entryPoints: [path.join(__dirname, 'entry.mjs')],
  bundle: true,
  minify: true,
  format: 'iife',
  globalName: '__nestorEChartsModule',
  target: ['es2020', 'firefox115', 'chrome115', 'edge115'],
  legalComments: 'none',
  banner: { js: banner },
  footer: { js: 'globalThis.nestorECharts = __nestorEChartsModule.default || __nestorEChartsModule.echarts;' },
  write: false,
});

const jsBytes = Buffer.from(result.outputFiles[0].contents);
const gzBytes = zlib.gzipSync(jsBytes, { level: 9, mtime: 0 });
const jsSha256 = crypto.createHash('sha256').update(jsBytes).digest('hex');
const gzSha256 = crypto.createHash('sha256').update(gzBytes).digest('hex');

const gzOutPath = path.join(vendorDir, 'echarts.nestor.min.js.gz');
fs.writeFileSync(gzOutPath, gzBytes);

const manifest = {
  package: 'echarts',
  version: echartsVersion,
  license: 'Apache-2.0',
  homepage: 'https://echarts.apache.org',
  file: 'echarts.nestor.min.js.gz',
  raw_bytes: jsBytes.length,
  gzip_bytes: gzBytes.length,
  raw_sha256: jsSha256,
  gzip_sha256: gzSha256,
  charts: ['Bar', 'Line', 'Pie', 'Scatter', 'Heatmap', 'Funnel', 'Treemap', 'Gauge'],
  components: ['Title', 'Tooltip', 'Grid', 'Legend', 'MarkLine', 'MarkPoint', 'MarkArea', 'VisualMap', 'DataZoom', 'Aria'],
  renderers: ['Canvas', 'SVG'],
};
fs.writeFileSync(
  path.join(vendorDir, 'echarts.manifest.json'),
  JSON.stringify(manifest, null, 2) + '\n',
  'utf8'
);

const noticesOut = [
  'THIRD-PARTY SOFTWARE NOTICES AND INFORMATION',
  '',
  `Apache ECharts ${echartsVersion} (modular tree-shaken bundle)`,
  'Homepage: https://echarts.apache.org',
  'License: Apache-2.0',
  `Bundle SHA-256 (gzip): ${gzSha256}`,
  `Bundle SHA-256 (raw):  ${jsSha256}`,
  '',
  '--- NOTICE ---',
  echartsNotice.trim(),
  '',
  '--- LICENSE ---',
  echartsLicense.trim(),
  '',
].join('\n');
fs.writeFileSync(path.join(repoRoot, 'THIRD_PARTY_NOTICES'), noticesOut, 'utf8');

console.log(
  `Built echarts.nestor.min.js.gz: raw=${jsBytes.length} B, gzip=${gzBytes.length} B, sha256(gz)=${gzSha256}`
);
