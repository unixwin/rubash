x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x$i" in
      a*)
        {
          printf '<%s>\n' "90:$x:$v"
          :
        } &>out
        echo "fd:$?"
        cat out
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
