endpoints=(<(echo low) >(cat) <(echo high))
printf '[%s]' "${endpoints[@]}"
