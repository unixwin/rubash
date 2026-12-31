x=a
v=$(
  if [[ -n $x ]]; then
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          a*|b*)
            printf '%s\n' "54:$x:$i:$j"
            [[ $x = a* ]]
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer bx
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
echo "end:$?:$x"
