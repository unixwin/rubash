if IFS= read -r -t .03 key < <(sleep .25; echo delayed); then echo "ready=$key"; else echo "limit=$?"; fi
