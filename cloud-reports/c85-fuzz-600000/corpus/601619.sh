x=a
if (( $# == 0 )); then
  for ((i=1;i<=3;i++)); do
    for j in a b; do
      if [[ $x = b* ]]; then continue 2; fi
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            printf '%s ' "58:$x:$1:$#"
            :
          } &>out
          echo "fd:$?"
          cat out
          return 3
        }
        inner "$@" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
      echo "iter:$?:$i"
    done
  done
else
  echo "no:$x"
fi
