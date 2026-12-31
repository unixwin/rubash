x=b
{
  read -r v
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    if (( i > 1 )); then break; fi
    (
      (
        if [[ -n $x ]]; then
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              (( n+=1 ))
              printf '%s ' "39:$x:$1:$#"
              false
            }
            ! inner b
            echo "fn:$?:$x"
          }
          outer a b
          trap - RETURN
        else
          echo "no:$x"
        fi
      ) &
      wait "$!"
      echo "wait:$?"
    )
    :
  done
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
