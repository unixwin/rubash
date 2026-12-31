x=by
(
  (
    trap 'echo "EXIT:$?:$x"' EXIT
    case "$x" in
      a*)
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          {
            read -r v
            printf '%s ' "18:$?:$x"
            :
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          if (( i > 1 )); then break; fi
          echo "iter:$?:$i"
        done
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit 3
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
