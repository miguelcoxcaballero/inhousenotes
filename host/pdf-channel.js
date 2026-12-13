// AndroidX WebMessageListener. Only one export and one frame are in flight.
// Each little-endian header carries the job, sequence, total PDF size and
// UTF-8 filename length. Android acknowledges the last frame after publication.
export async function writeAndroidPdf(channel, job, blob, name, limit) {
  const filename = new TextEncoder().encode(name);
  if (!blob?.size || !limit || !filename.length || filename.length > 1024) throw Error('Invalid PDF');
  try {
    for (let at = 0, seq = 0; at < blob.size; at += limit, seq++) {
      const header = new DataView(new ArrayBuffer(20));
      header.setUint32(0, job, true);
      header.setUint32(4, seq, true);
      header.setFloat64(8, blob.size, true);
      header.setUint32(16, seq ? 0 : filename.length, true);
      const packet = new Blob([header, seq ? '' : filename, blob.slice(at, at + limit)]);
      await send(channel, packet, job + ':' + seq);
    }
  } catch (error) {
    try { channel.postMessage('cancel:' + job); } catch (_) { /* page detached */ }
    throw error;
  }
}

function send(channel, packet, expected) {
  return new Promise((resolve, reject) => {
    let pending = true;
    const finish = error => {
      if (!pending) return;
      pending = false;
      clearTimeout(timer);
      channel.onmessage = null;
      if (error) reject(error);
      else resolve();
    };
    const timer = setTimeout(() => finish(Error('Android PDF timeout')), 30_000);
    packet.arrayBuffer().then(buffer => {
      if (!pending) return;
      channel.onmessage = ({ data }) => {
        if (data === expected) finish();
        else if (data === '!' + expected) finish(Error('Android PDF write failed'));
      };
      channel.postMessage(buffer);
    }).catch(finish);
  });
}
