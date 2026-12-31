x=ax
case "$x$i" in
  a*)
    v=$(
      outer() {
        local x=$1
        inner() {
          local v=$x
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          (( n+=1 ))
          printf '<%s>\n' "19:$x:$v"
          [[ $x = a* ]]
          trap - RETURN
          return 0
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer a b
    )
    echo "sub:$?:$v"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
