x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      a|b?)
        v=$(
          (( n+=1 ))
          printf '<%s>\n' "60:$x:$i:$j"
          :
        )
        echo "sub:$?:$v"
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
