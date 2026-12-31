x=ax
set -o pipefail
{
  (
    set -m
    (
      i=0
      while (( i < 2 )); do
        (( ++i ))
        :
        outer() {
          local x=$1
          inner() {
            local x=$1
            ! false && {
              set -T
              trap 'echo "RETURN:$?:$x" >&2' RETURN
              x+=z
              printf '<%s>\n' "43:$x:$1:$#"
              :
              trap - RETURN
            } || echo "fallback:$?"
            return 3
          }
          inner "$x" next || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        if (( i == 2 )); then break; fi
      done
      exit 3
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
