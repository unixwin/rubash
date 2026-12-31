x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    v=$(
      (
        set -m
        (
          (( n+=1 ))
          printf '%s ' "25:$x:$1:$#"
          :
          exit 3
        ) &
        wait %1
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
    return "$?"
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
echo "end:$?:$x"
