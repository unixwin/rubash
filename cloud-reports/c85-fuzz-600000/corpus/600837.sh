x=ax
case "$x$1" in
  a*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        for i in 1 2 3; do
          for j in a b; do
            if [[ $x = b* ]]; then continue 2; fi
            v=$(
              trap 'echo "DEBUG:$?:$x"' DEBUG
              x+=z
              printf '%s\0' "97:$x:$v"
              :
              trap - DEBUG
            )
            echo "sub:$?:$v"
            :
          done
        done
        return 0
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
