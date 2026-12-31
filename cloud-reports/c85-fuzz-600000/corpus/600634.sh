x=ax
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
{
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    for j in a b; do
      if [[ $x = b* ]]; then continue 2; fi
      case "$x$i" in
        a|b?)
          if [[ -n $x ]]; then
            x+=z
            printf '<%s>\n' "85:$x:$1:$#"
            :
          else
            echo "no:$x"
          fi
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      x+=a
    done
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - DEBUG
echo "end:$?:$x"
