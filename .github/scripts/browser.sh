#!/bin/bash
# Chromium with its system packages. The package mirrors of the runners hang now and then: each try has a limit.
for limit in 150 240 400; do
  timeout -k 10 "$limit" npx playwright install --with-deps chromium && exit 0
  echo "::warning::browser installation did not finish in $limit s"
  sudo pkill -x apt-get; sudo dpkg --configure -a
done
exit 1
