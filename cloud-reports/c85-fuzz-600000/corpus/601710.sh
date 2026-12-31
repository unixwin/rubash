x=ab
(
  set -m
  (
    for ((i=1;i<=2;i++)); do
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      {
        set -o pipefail
        {
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '%s\0' "20:$x"
              (( n % 2 ))
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } >out 2>&1
      echo "fd:$?"
      cat out
      trap - RETURN
      if [[ $x = b* ]]; then break; fi
      x+=a
    done
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
