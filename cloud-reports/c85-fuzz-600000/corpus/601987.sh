x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        for i in 1 2 3; do
          :
          x+=z
          printf '%s\0' "86:$x:$i:$j" >&2
          [[ $x = a* ]]
          if [[ $x = b* ]]; then break; fi
        done
        exit "$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer a b
