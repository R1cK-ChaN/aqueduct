// Split bytes at LF so a broken UTF-8 row cannot hide earlier rows in its chunk.
async function readSessionLines(file, acceptLine, progress, chunkBytes = 512 * 1024) {
  const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  let pending = "";
  for (let offset = 0; offset < file.size; offset += chunkBytes) {
    const end = Math.min(offset + chunkBytes, file.size);
    const bytes = new Uint8Array(await file.slice(offset, end).arrayBuffer());
    let start = 0;
    for (let lf = bytes.indexOf(10); lf !== -1; lf = bytes.indexOf(10, start)) {
      const line = pending + decoder.decode(bytes.subarray(start, lf));
      if (!acceptLine(line)) return;
      pending = "";
      start = lf + 1;
    }
    pending += decoder.decode(bytes.subarray(start), { stream: true });
    progress(end);
  }
  pending += decoder.decode();
  if (pending.length) acceptLine(pending);
}

globalThis.readSessionLines = readSessionLines;
