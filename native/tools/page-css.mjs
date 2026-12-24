// The style sheets of the page, in the order the browser applies them: from `overlay` where it has the file.
import fs from 'node:fs';
import path from 'node:path';

export function pageCss(root, overlay = root) {
  const read = f => fs.readFileSync([path.join(overlay, f), path.join(root, f)].find(p => fs.existsSync(p)), 'utf8');
  return [read('offline-v5.css'), read('vendor/fonts/ui.css'), /<style>([\s\S]*?)<\/style>/.exec(read('index.html'))[1], read('shared/inhouse-services-updater/updater.css')].join('\n');
}
