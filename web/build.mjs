// Builds the page into dist/, which the Rust app embeds. Run `npm install && npm run build` after changing src/.
import { build } from 'esbuild';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';

mkdirSync('dist', { recursive: true });
const shared = { bundle: true, minify: true, legalComments: 'eof', logLevel: 'warning' };
await build({ ...shared, entryPoints: ['src/app.js'], outfile: 'dist/app.js', format: 'esm', loader: { '.svg': 'text' } });
await build({ ...shared, entryPoints: ['src/app.css'], outfile: 'dist/app.css', external: ['/font.woff2'] });
await build({ ...shared, entryPoints: ['src/account.js'], outfile: 'dist/account.js', format: 'esm', loader: { '.svg': 'text' } });
await build({ ...shared, entryPoints: ['src/account.css'], outfile: 'dist/account.css', external: ['/font.woff2'] });
await build({ ...shared, entryPoints: ['src/public.js'], outfile: 'dist/public.js', format: 'esm', loader: { '.svg': 'text' } });
await build({ ...shared, entryPoints: ['src/public.css'], outfile: 'dist/public.css', external: ['/font.woff2'] });
copyFileSync('node_modules/@fontsource-variable/google-sans-flex/files/google-sans-flex-latin-full-normal.woff2', 'dist/font.woff2');
// Sent compressed to browsers that take it, which over a slow link is about a quarter of the wait.
for (const file of ['dist/app.js', 'dist/app.css', 'dist/account.js', 'dist/account.css', 'dist/public.js', 'dist/public.css']) writeFileSync(`${file}.gz`, gzipSync(readFileSync(file), { level: 9 }));
