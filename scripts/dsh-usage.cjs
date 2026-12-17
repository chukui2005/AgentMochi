// Read only the selected local DSH v4 session. Never print prompts or tool payloads.
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const zlib = require('node:zlib');

const id = process.argv[2];
if (!/^session-[a-f0-9-]{36}$/.test(id ?? '')) throw Error('Expected a DSH session ID');
const home = process.env.DSH_HOME || path.join(os.homedir(), '.dsh');
const root = path.resolve(__dirname, '..');
const dir = '--' + root.replace(/[:\\/]+/g, '-') + '--';
const file = path.join(home, 'sessions', dir, id, 'session.v4.jsonl.zstd');
let bytes = fs.readFileSync(file);
const chunks = [];
while (bytes.length) {
  const {buffer, engine} = zlib.zstdDecompressSync(bytes, {info: true});
  if (!engine.bytesWritten) throw Error('Unreadable frame');
  chunks.push(buffer);
  bytes = bytes.subarray(engine.bytesWritten);
}
const rows = Buffer.concat(chunks).toString('utf8').trim().split('\n').map(line => JSON.parse(line));
if (rows[0].cwd?.toLowerCase() !== root.toLowerCase()) throw Error('Unexpected workspace');
const counts = {inputTokens: 0, cacheReadTokens: 0, outputTokens: 0, totalTokens: 0};
let start, activeMs = 0, turns = 0, reports = 0;
for (const row of rows) {
  if (row.type === 'turn/start') {
    if (start !== undefined) throw Error('Overlapping turns');
    start = row.time;
  }
  if (row.type === 'turn/end') {
    if (start === undefined || row.time < start) throw Error('Invalid turn time');
    activeMs += row.time - start;
    start = undefined;
    turns++;
  }
  if (row.type === 'assistant/message' && row.data.usage) {
    reports++;
    for (const field of Object.keys(counts)) counts[field] += row.data.usage[field] ?? 0;
  }
}
if (start !== undefined || !reports) throw Error('Session incomplete or missing usage');
console.log(JSON.stringify({turns, activeMs, reports, ...counts}));
