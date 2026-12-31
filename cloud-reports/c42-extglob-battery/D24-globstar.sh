shopt -s extglob
shopt -s globstar
mkdir -p x/z
: >a.flac >x/b.ogg >x/c.jpg >x/z/d.ogg >x/z/q.mp3
set -- **/*.@(flac|ogg)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
