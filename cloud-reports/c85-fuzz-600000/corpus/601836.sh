x=ax
v=$(
  (( $# == 0 )) && {
    (
      (
        outer() {
          local x=$1
          inner() {
            local v=$x
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            x+=z
            printf '%s\n' "79:$x:$i:$j"
            (exit 7)
            trap - ERR
            return 3
          }
          inner b
          echo "fn:$?:$x"
        }
        outer a b
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  } || echo "fallback:$?"
)
echo "sub:$?:$v"
