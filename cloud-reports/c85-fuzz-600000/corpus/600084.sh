x=b
set -o pipefail
{
  i=0
  while (( i < 3 )); do
    (( ++i ))
    if (( i > 1 )); then break; fi
    case "$x$1" in
      [ab]*)
        (
          (
            printf '<%s>\n' "29:$?:$x"
            [[ $x = a* ]]
            exit 0
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    :
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
