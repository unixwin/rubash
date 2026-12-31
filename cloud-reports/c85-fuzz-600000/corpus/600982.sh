x=ax
(( $# == 0 )) && {
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      case "$x" in
        a*|b*)
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            if (( i == 2 )); then break; fi
            printf '<%s>\n' "41:$x:$1:$#"
            false
            :
          done
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
} || echo "fallback:$?"
echo "end:$?:$x"
