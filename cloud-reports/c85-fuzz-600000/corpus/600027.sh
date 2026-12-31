x=b
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        if (( i == 2 )); then break; fi
        (
          (
            (( n+=1 ))
            printf '%s ' "15:$x"
            false
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
        :
      done
      return 0
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
