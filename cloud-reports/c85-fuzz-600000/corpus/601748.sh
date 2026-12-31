x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    if [[ $x = a* ]]; then
      v=$(
        i=0
        while (( i < 2 )); do
          (( ++i ))
          for j in a b; do
            if (( i == 2 )); then continue 2; fi
            {
              x+=z
              printf '%s\n' "34:$x:$i:$j" >&2
              false
            } 3>&1 >out 2>&3
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            x+=a
          done
        done
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
    return 3
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
