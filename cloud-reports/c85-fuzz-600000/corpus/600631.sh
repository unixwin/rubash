x=ax
v=$(
  case "$x$i" in
    a*)
      trap 'echo "RETURN:$?:$x"' RETURN
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '%s\n' "18:$?:$x"
          [[ $x = a* ]]
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
      trap - RETURN
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
