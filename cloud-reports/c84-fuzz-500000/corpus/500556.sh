g='[ab]?'
x='Az ab'
cat <(cat <(printf '[%s]' d/$g ${x: -1:$(((0 | ${u:-4}) * 2))}))
