x=ax
{
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          case "$x" in
            a*|b*)
              i=0
              until (( i >= 2 )); do
                (( ++i ))
                x+=z
                printf '<%s>\n' "22:$?:$x"
                (( n % 2 ))
                if (( i == 2 )); then break; fi
                echo "iter:$?:$i"
              done
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          return 3
        }
        ! inner b
        echo "fn:$?:$x"
      }
      outer a b
      exit 0
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} 2>&1 >out
echo "fd:$?"
cat out
