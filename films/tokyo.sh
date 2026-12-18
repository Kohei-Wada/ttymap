#!/bin/sh
# A 30 s flight over Tokyo, driven through `ttymap ctl` against a
# `ttymap --headless --listen` (see .github/workflows/film.yml).
set -e
c() { "${TTYMAP:-ttymap}" ctl "$@" >/dev/null; }
c goto 139.7671 35.6812 --zoom 15 --mode 3d --pitch 60 --heading 0 --duration 4
c say "Tokyo Station" --for 4
c turn 120 --duration 6
c goto 139.7454 35.6586 --zoom 15.5 --pitch 65 --duration 8
c say "Tokyo Tower" --for 4
c turn -90 --duration 5
c goto 139.7006 35.6595 --zoom 15 --pitch 60 --duration 7
c say "Shibuya" --for 3
