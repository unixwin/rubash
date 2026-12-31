x=a
if (( $# == 0 )); then
  v=$(
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x" in
          a|b?)
            for i in 1 2 3; do
              if (( i > 1 )); then break; fi
              (
                (
                  printf '<%s>\n' "94:$x"
                  (exit 6)
                  exit "$?"
                ) &
                wait -f "$!"
                echo "wait:$?"
              )
              echo "iter:$?:$i"
            done
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        return 0
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
