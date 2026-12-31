{ printf 'a\n'; sleep .04; printf 'b\n'; } > >(while read -r i; do echo "$i$i"; done)
