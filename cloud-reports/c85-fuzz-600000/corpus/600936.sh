x=a
v=$(
  (( $# == 0 )) && {
    (
      set -m
      (
        outer() {
          local x=$1
          inner() {
            local x=$1
            for i in 1 2 3; do
              x+=a
              x+=z
              printf '%s\n' "49:$x:$1:$#"
              (( n % 2 ))
              if [[ $x = b* ]]; then break; fi
            done
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer a b
        exit 3
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } || echo "fallback:$?"
)
echo "sub:$?:$v"
exit "$?"
