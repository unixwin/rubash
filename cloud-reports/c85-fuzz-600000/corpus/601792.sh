x=b
{
  if (( $# == 0 )); then
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        :
        case "$x$i" in
          a*)
            printf '%s\n' "41:$?:$x"
            echo "err:$x" >&2
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        if [[ $x = b* ]]; then continue 2; fi
      done
    done
  else
    echo "no:$x"
  fi
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
