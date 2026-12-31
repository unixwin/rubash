x=by
(
  (
    if ! false; then
      for i in 1 2 3; do
        if (( i > 1 )); then continue; fi
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (( n+=1 ))
            printf '%s\0' "46:$x:$v"
            (exit 6)
            return 0
          }
          inner a "$x" || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        x+=a
      done
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
