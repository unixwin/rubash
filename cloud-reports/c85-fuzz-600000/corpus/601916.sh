x=by
if (( $# == 0 )); then
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          a*|b*)
            set -T
            trap 'echo "DEBUG:$?:$x"' DEBUG
            v=$(
              (( n+=1 ))
              printf '<%s>\n' "23:$x:$1:$#"
              :
            )
            echo "sub:$?:$v"
            trap - DEBUG
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      inner b
      echo "fn:$?:$x"
    }
    outer a b
  } &>out <<<"in-$x"
  echo "fd:$?"
  cat out
else
  echo "no:$x"
fi
