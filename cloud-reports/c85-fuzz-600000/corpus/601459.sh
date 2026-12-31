x=ab
(( $# == 0 )) && {
  case "$x" in
    a*|b*)
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      {
        (( n+=1 ))
        printf '<%s>\n' "92:$x:$i:$j"
        :
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - DEBUG
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
