while read -r l; do echo "[$l]"; done < <(for i in 4 6; do sleep .02; echo "$i"; done)
