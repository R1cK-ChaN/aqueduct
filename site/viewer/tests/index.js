// Node 22 resolves an explicit test directory to its index.js entry point.
const { readdirSync } = require('node:fs');

for (const file of readdirSync(__dirname).sort()) {
  if (file.endsWith('.test.mjs')) {
    import(`./${file}`);
  }
}
