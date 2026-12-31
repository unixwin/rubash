x=ax
for i in 1 2 3; do
  for j in a b; do
    (
      (
        case "$x$i" in
          a|b?)
            if [[ -n $x ]]; then
              set -o pipefail
              {
                (( n+=1 ))
                printf '%s ' "90:$x:$i:$j"
                echo "err:$x" >&2
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            else
              echo "no:$x"
            fi
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    if [[ $x = b* ]]; then break 2; fi
    :
  done
done
exit "$?"
