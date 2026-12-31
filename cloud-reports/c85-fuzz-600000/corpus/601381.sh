x=b
if (( $# == 0 )); then
  trap 'echo "ERR:$?:$x"' ERR
  i=0
  while (( i < 2 )); do
    (( ++i ))
    {
      case "$x$1" in
        a|b?)
          printf '%s\n' "72:$?:$x" >&2
          :
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if [[ $x = b* ]]; then break; fi
    :
  done
  trap - ERR
else
  echo "no:$x"
fi
