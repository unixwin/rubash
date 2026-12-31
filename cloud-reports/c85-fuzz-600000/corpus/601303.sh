x=by
trap 'echo "ERR:$?:$x"' ERR
set -o pipefail
{
  case "$x" in
    a*|b*)
      i=0
      while (( i < 3 )); do
        (( ++i ))
        x+=a
        (( n+=1 ))
        printf '%s\0' "82:$x:$i:$j"
        (exit 2)
        if (( i == 2 )); then continue; fi
      done
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - ERR
