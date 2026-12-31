x=a
{
  for ((i=1;i<=3;i++)); do
    for j in a b; do
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x" in
            [ab]*)
              x+=z
              printf '%s\n' "50:$x:$v"
              :
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return "$?"
        }
        inner "$x" next && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
      if [[ $x = b* ]]; then continue 2; fi
      echo "iter:$?:$i"
    done
  done
} >>out 2>&1
echo "fd:$?"
cat out
echo "end:$?:$x"
