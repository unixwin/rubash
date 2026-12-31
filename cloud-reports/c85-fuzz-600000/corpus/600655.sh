x=by
trap 'echo "EXIT:$?:$x"' EXIT
case "$x" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        (
          set -m
          (
            for ((i=1;i<=2;i++)); do
              :
              printf '%s ' "86:$x"
              false
              if [[ $x = b* ]]; then break; fi
            done
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
        return 0
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
