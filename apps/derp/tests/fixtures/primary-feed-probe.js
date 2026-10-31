// Test content only: ordinary browser input/fetch alongside four native apps.
// Native app documents take no branch and keep their production frontend.
;(() => {
  if (window.derpDesktop) return
  const button = document.createElement('button')
  button.textContent = 'PRIMARY FETCH PROBE'
  button.style.cssText = 'position:fixed;right:20px;bottom:40px;width:220px;height:48px;background:#274469;color:white;border:0;z-index:2147483647'
  button.onclick = async () => {
    button.disabled = true
    try {
      const response = await fetch('/api/files?virtual_browser=true&dir=CopyTarget&offset=0&broker_primary_probe=1')
      const body = await response.text()
      const files = JSON.parse(body).files
      const file = Array.isArray(files) && files.length === 1 ? files[0] : undefined
      if (!response.ok || !file || file.name !== 'keep.txt' || file.path !== 'CopyTarget/keep.txt' || file.size !== 12 || file.isDirectory !== false || file.type !== 'text' || file.extension !== 'txt')
        throw new Error('Primary fixture response differs')
      button.textContent = 'PRIMARY FETCH OK'
      button.style.background = '#009966'
    } catch {
      button.textContent = 'PRIMARY FETCH FAILED'
      button.style.background = '#aa0033'
    } finally { button.disabled = false }
  }
  document.body.appendChild(button)
})()
