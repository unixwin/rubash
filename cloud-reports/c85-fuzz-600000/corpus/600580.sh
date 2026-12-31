x=ab
v=$(
  case "$x" in
    a*)
      outer() {
        local x=$1
        inner() {
          local x=$1
          trap 'echo "RETURN:$?:$x"' RETURN
          (( n+=1 ))
          printf '<%s>\n' "2:$?:$x"
          (( n % 2 ))
          trap - RETURN
          return 3
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
