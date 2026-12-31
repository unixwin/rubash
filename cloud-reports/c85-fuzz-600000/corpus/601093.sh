x=b
! false && {
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local x=$1
        (( n+=1 ))
        printf '%s\0' "17:$?:$x"
        :
        return "$?"
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  } >>out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
exit "$?"
