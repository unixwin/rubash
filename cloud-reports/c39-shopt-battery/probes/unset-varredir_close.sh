shopt -u varredir_close
true {fd}>sink
echo ink >&"$fd"
cat sink
