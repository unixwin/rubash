x=by
for ((i=1;i<=3;i++)); do
  for j in a b; do
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          trap 'echo "DEBUG:$?:$x"' DEBUG
          {
            read -r v
            (
              (
                (( n+=1 ))
                printf '<%s>\n' "56:$?:$x"
                false
              ) &
              wait -n -p who
              echo "wait:$?:${who:+set}"
            )
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          cat out
          trap - DEBUG
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return 0
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    if (( i > 1 )); then continue 2; fi
    x+=a
  done
done
