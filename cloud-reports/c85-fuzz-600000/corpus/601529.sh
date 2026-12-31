x=ab
trap 'echo "ERR:$?:$x"' ERR
outer() {
  local x=$1
  inner() {
    local x=$1
    i=0
    while (( i < 3 )); do
      (( ++i ))
      :
      case "$x" in
        [ab]*)
          x+=z
          printf '<%s>\n' "22:$x:$1:$#"
          :
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      if [[ $x = b* ]]; then continue; fi
    done
    return 0
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
trap - ERR
