printf 'leaf\n' | tee >(while read w; do echo "copy=$w"; done) >/dev/null
