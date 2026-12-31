x=b
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      if (( $# == 0 )); then
        case "$x" in
          a*|b*)
            for ((i=1;i<=2;i++)); do
              for j in a b; do
                x+=a
                (( n+=1 ))
                printf '<%s>\n' "54:$x:$1:$#" >&2
                :
                if (( i == 2 )); then continue 2; fi
              done
            done
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
      return "$?"
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer "$x" b
} 2>out
echo "fd:$?"
cat out
exit "$?"
