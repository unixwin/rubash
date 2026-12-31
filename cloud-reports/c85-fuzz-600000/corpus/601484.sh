x=ax
{
  (( $# == 0 )) && {
    (
      (
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            v=$(
              case "$x$1" in
                a|b?)
                  (( n+=1 ))
                  printf '<%s>\n' "31:$?:$x"
                  [[ $x = a* ]]
                ;;&
                b*|*a) echo "also:$?:$x" ;;&
                *) echo "other:$x" ;;
              esac
            )
            echo "sub:$?:$v"
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer a b
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } || echo "fallback:$?"
} >>out 2>&1
echo "fd:$?"
cat out
