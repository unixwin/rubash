x=ax
(
  set -m
  (
    {
      read -r v
      (( $# == 0 )) && {
        set -o pipefail
        {
          trap 'echo "RETURN:$?:$x"' RETURN
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              x+=z
              printf '<%s>\n' "56:$x:$1:$#"
              (exit 0)
              return 3
            }
            inner b && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer bx
          trap - RETURN
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } || echo "fallback:$?"
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
