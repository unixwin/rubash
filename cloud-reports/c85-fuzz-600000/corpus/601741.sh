x=ab
(
  set -m
  (
    {
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        if (( i > 1 )); then continue; fi
        outer() {
          local x=$1
          inner() {
            local x=$1
            (( n+=1 ))
            printf '%s\n' "87:$x:$v" >&2
            false
            return "$?"
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer bx
        echo "iter:$?:$i"
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
echo "end:$?:$x"
