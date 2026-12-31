x=ab
trap 'echo "ERR:$?:$x" >&2' ERR
for i in 1 2 3; do
  if (( i == 2 )); then continue; fi
  {
    if ! false; then
      (
        set -m
        (
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              printf '<%s>\n' "22:$x:$v"
              echo "err:$x" >&2
              return 0
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
        ) &
        wait %1
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  echo "iter:$?:$i"
done
trap - ERR
exit "$?"
