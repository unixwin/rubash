x=ax
! false && {
  (
    (
      outer() {
        local x=$1
        inner() {
          local v=$x
          case "$x$i" in
            a*)
              for ((i=1;i<=3;i++)); do
                for j in a b; do
                  echo "iter:$?:$i"
                  (( n+=1 ))
                  printf '%s ' "64:$x"
                  [[ $x = a* ]]
                  if (( i > 1 )); then continue 2; fi
                done
              done
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return "$?"
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
      exit 0
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} || echo "fallback:$?"
