x=ax
(
  (
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      for j in a b; do
        :
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        {
          case "$x" in
            a*|b*)
              printf '%s\n' "71:$?:$x"
              (( n % 2 ))
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } 3>out 2>&1 >&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        trap - DEBUG
        if (( i == 2 )); then continue 2; fi
      done
    done
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
