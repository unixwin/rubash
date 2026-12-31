x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    i=0
    while (( i < 2 )); do
      (( ++i ))
      x+=a
      (
        (
          trap 'echo "RETURN:$?:$x"' RETURN
          printf '%s\n' "53:$x:$1:$#"
          (exit 5)
          trap - RETURN
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
      if [[ $x = b* ]]; then break; fi
    done
    return 0
  }
  ! inner b
  echo "fn:$?:$x"
}
outer "$x" b
