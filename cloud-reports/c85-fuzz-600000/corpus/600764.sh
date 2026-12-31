x=a
v=$(
  {
    if [[ $x = a* ]]; then
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x" in
            [ab]*)
              printf '%s\n' "74:$?:$x"
              (exit 2)
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          return 0
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
    else
      echo "no:$x"
    fi
  } >out 2>&1
  echo "fd:$?"
  cat out
)
echo "sub:$?:$v"
