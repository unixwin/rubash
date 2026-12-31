x=b
(
  set -m
  (
    trap 'echo "EXIT:$?:$x"' EXIT
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      if [[ $x = b* ]]; then continue; fi
      {
        case "$x" in
          a*|b*)
            printf '%s ' "78:$?:$x" >&2
            (( n % 2 ))
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      x+=a
    done
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
