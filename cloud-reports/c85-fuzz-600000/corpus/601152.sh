x=ab
case "$x" in
  a*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        for ((i=1;i<=2;i++)); do
          if (( i > 1 )); then break; fi
          (
            set -m
            (
              v=$(
                printf '%s ' "89:$x:$i:$j"
                :
              )
              echo "sub:$?:$v"
            ) &
            wait "$!"
            echo "wait:$?"
          )
          echo "iter:$?:$i"
        done
        return 0
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
