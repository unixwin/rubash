x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    echo "iter:$?:$i"
    set -o pipefail
    {
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      {
        read -r v
        (
          (
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                x+=z
                printf '%s\n' "81:$?:$x" >&2
                (exit 1)
                return "$?"
              }
              inner "$@"
              echo "fn:$?:$x"
            }
            outer bx
            exit 0
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      } 2>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - RETURN
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if [[ $x = b* ]]; then break 2; fi
  done
done
echo "end:$?:$x"
