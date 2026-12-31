x=ab
v=$(
  outer() {
    local x=$1
    inner() {
      local x=$1
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        for j in a b; do
          if (( i > 1 )); then continue 2; fi
          {
            read -r v
            trap 'echo "ERR:$?:$x"' ERR
            (( n+=1 ))
            printf '%s\0' "34:$x"
            (( n % 2 ))
            trap - ERR
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          x+=a
        done
      done
      return 0
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
)
echo "sub:$?:$v"
