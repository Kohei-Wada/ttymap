# ttymap flight demo: fly toward Mt. Fuji from north of Lake Kawaguchi, climb, bank past it, then zoom into the cockpit.
# Needs the `tps` plugin (`f`). Run from repo root: `vhs vhs/flight.tape` → assets/flight.mp4
# Re-encode to under 10 MB before uploading it for the README (two passes keep the size on target):
#   ffmpeg -i assets/flight.mp4 -c:v libx264 -vf scale=1600:-2 -b:v 3850k -preset slow -pix_fmt yuv420p -pass 1 -f null /dev/null
#   ffmpeg -i assets/flight.mp4 -c:v libx264 -vf scale=1600:-2 -b:v 3850k -preset slow -pix_fmt yuv420p -pass 2 -movflags +faststart out.mp4

Output assets/flight.mp4
Set FontSize 16
Set FontFamily "DejaVu Sans Mono"
Set LineHeight 1.0
Set LetterSpacing 0
Set Padding 10
Set Width 1920
Set Height 1080
Set Framerate 30
Set TypingSpeed 80ms

Hide
Type `clear && ttymap --lat 35.56 --lon 138.755 --zoom 12.2 -c 'ttymap.map.set_camera{ mode = "3d", heading = 188, pitch = 78 }'`
Enter
Sleep 6s
Show
Sleep 2s
Type "f"
Sleep 1500ms
Type@40ms "kkkkkkkkkkkkkkkkk"
Type@700ms "KKKKKKKKKKKKKK"
Type@700ms "ll"
Sleep 1500ms
Type "a"
Sleep 1500ms
Type "a"
Sleep 800ms
Type@700ms "hh"
Sleep 3000ms
Hide
Type "q"
