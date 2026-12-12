# ttymap 3D demo: Shinjuku, a full turn and a tilt, then Tokyo Skytree.
# Run from repo root: `vhs vhs/3d.tape` → assets/3d.mp4
# Re-encode to under 10 MB before uploading it for the README:
#   ffmpeg -i assets/3d.mp4 -c:v libx264 -vf scale=1600:-2 -b:v 2150k -preset slow -pix_fmt yuv420p -movflags +faststart out.mp4

Output assets/3d.mp4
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
Type "clear && ttymap --lat 35.6917 --lon 139.6950 --zoom 15"
Enter
Sleep 4s
Show
Sleep 2s
Type "3"
Sleep 2500ms
Type@90ms ">>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>"
Sleep 1s
Type@150ms "(((("
Sleep 1s
Type@90ms "<<<<<<<<<<<<<<<<<<<<<<<<"
Sleep 1500ms
Type "3"
Sleep 2500ms
Hide
Type "q"
Sleep 500ms
Type "clear && ttymap --lat 35.7030 --lon 139.8107 --zoom 15"
Enter
Sleep 4s
Show
Sleep 1s
Type "3"
Sleep 2500ms
Type@150ms "(((("
Sleep 1s
Type@90ms ">>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>>"
Sleep 2500ms
Hide
Type "q"
