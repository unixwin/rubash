x=ax
set -E
trap 'echo "ERR:$?:$x"' ERR
case "$x" in
  a*)
    {
      i=0
      while (( i < 3 )); do
        (( ++i ))
        if (( i > 1 )); then break; fi
        outer() {
          local x=$1
          inner() {
            local x=$1
            printf '<%s>\n' "3:$x:$1:$#"
            (( n % 2 ))
            return 0
          }
          ! inner "$@"
          echo "fn:$?:$x"
        }
        outer a b
        x+=a
      done
    } 3>&1 >out 2>&3
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - ERR
echo "end:$?:$x"
