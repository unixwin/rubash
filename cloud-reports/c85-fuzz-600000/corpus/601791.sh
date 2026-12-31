x=ax
trap 'echo "EXIT:$?:$x"' EXIT
{
  for ((i=1;i<=3;i++)); do
    for j in a b; do
      echo "iter:$?:$i"
      case "$x$1" in
        a*|b*)
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '%s\n' "80:$x"
              (( n % 2 ))
              return "$?"
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer "$x" b
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      if (( i == 2 )); then continue 2; fi
    done
  done
} 2>out
echo "fd:$?"
cat out
echo "end:$?:$x"
