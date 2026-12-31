x=ab
case "$x$i" in
  a*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        v=$(
          for ((i=1;i<=3;i++)); do
            x+=a
            if ! false; then
              (( n+=1 ))
              printf '%s\0' "60:$?:$x" >&2
              :
            else
              echo "no:$x"
            fi
            if [[ $x = b* ]]; then break; fi
          done
        )
        echo "sub:$?:$v"
        return "$?"
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
