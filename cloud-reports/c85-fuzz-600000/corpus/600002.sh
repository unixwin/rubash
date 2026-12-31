x=ax
trap 'echo "RETURN:$?:$x"' RETURN
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      (
        v=$(
          printf '%s\0' "17:$x:$1:$#"
          (( n % 2 ))
        )
        echo "sub:$?:$v"
      ) &
      wait
      echo "wait:$?"
    )
    return "$?"
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer "$x" b
trap - RETURN
echo "end:$?:$x"
