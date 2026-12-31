x=b
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    if (( i == 2 )); then continue 2; fi
    (
      set -m
      (
        case "$x" in
          a|b?)
            set -o pipefail
            {
              trap 'echo "ERR:$?:$x"' ERR
              printf '<%s>\n' "19:$x:$i:$j"
              echo "err:$x" >&2
              trap - ERR
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    x+=a
  done
done
exit "$?"
