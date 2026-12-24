document.addEventListener("DOMContentLoaded", () => {
    const sidebar = document.querySelector("#mdbook-sidebar")
    const main = document.querySelector("main")
    if (!sidebar || !main) return

    const skip = document.querySelector(".skip")
    sidebar.before(skip)
    main.id = "manual"
    main.tabIndex = -1
    skip.href = "#manual"
    const toggle = document.querySelector("#mdbook-sidebar-toggle")
    toggle.tabIndex = 0
    toggle.setAttribute("role", "button")
    toggle.addEventListener("keydown", event => {
        if (event.key === "Enter" || event.key === " ") {
            event.preventDefault()
            toggle.click()
            if (toggle.getAttribute("aria-expanded") === "true") {
                (sidebar.querySelector("a.active") || sidebar.querySelector(".chapter a")).focus()
            }
        }
    })

    sidebar.addEventListener("keydown", event => {
        if (event.key === "Escape") {
            toggle.click()
            toggle.focus()
        }
    })

    const brand = document.createElement("a")
    brand.href = path_to_root + "index.html"
    brand.className = "brand"
    brand.textContent = "ralph"
    brand.setAttribute("aria-label", "ralph home")
    sidebar.prepend(brand)
    document.querySelector(".menu-title").remove()
    toggle.after(brand.cloneNode(true))

    const chapters = [...sidebar.querySelectorAll(".chapter-item > span > a")]
    const active = chapters.find(link => link.classList.contains("active"))
    if (active) {
        active.setAttribute("aria-current", "page")
        let section
        for (const title of sidebar.querySelectorAll(".part-title")) {
            if (title.compareDocumentPosition(active) & Node.DOCUMENT_POSITION_FOLLOWING) section = title
        }
        if (section && main.firstElementChild.matches("h1")) {
            const label = document.createElement("div")
            label.className = "section-name"
            label.textContent = section.textContent
            main.prepend(label)
        }
    }
    for (const link of document.querySelectorAll(".mobile-nav-chapters")) {
        const chapter = chapters.find(item => item.href === link.href)
        if (chapter) {
            link.append(chapter.textContent)
            link.setAttribute("aria-label", link.title + ", " + chapter.textContent)
        }
    }

    const search = document.querySelector("#mdbook-searchbar")
    if (search) {
        document.querySelector("#mdbook-theme-toggle").before(document.querySelector("#mdbook-search-toggle"))
        search.placeholder = "Search all of ralph…"
        search.setAttribute("aria-label", "Search documentation")
        search.setAttribute("aria-describedby", "mdbook-searchresults-header")
    }

    const regions = main.querySelectorAll(".table-wrapper, pre > code")
    const updateScroll = region => {
        region.tabIndex = region.scrollWidth > region.clientWidth ? 0 : -1
    }
    const resize = new ResizeObserver(entries => {
        for (const entry of entries) updateScroll(entry.target)
    })
    for (const region of regions) {
        resize.observe(region)
        region.addEventListener("keydown", event => {
            if (event.key === "ArrowLeft" || event.key === "ArrowRight") event.stopPropagation()
        })
    }
    document.fonts.ready.then(() => regions.forEach(updateScroll))

    for (const table of main.querySelectorAll("table")) {
        const headings = [...table.tHead.rows[0].cells]
        if (headings.length < 3) continue
        table.classList.add("records")
        table.setAttribute("role", "table")
        for (const row of table.rows) row.setAttribute("role", "row")
        for (const heading of headings) heading.setAttribute("role", "columnheader")
        for (const cell of table.querySelectorAll("td")) {
            cell.setAttribute("role", "cell")
            const label = document.createElement("span")
            label.className = "field"
            label.setAttribute("aria-hidden", "true")
            label.textContent = headings[cell.cellIndex].textContent
            cell.prepend(label)
        }
    }

    const outline = sidebar.querySelector(".on-this-page")
    if (!outline) return
    if (main.querySelector(".cover")) return outline.remove()
    const panel = document.createElement("details")
    panel.className = "contents"
    const summary = document.createElement("summary")
    summary.textContent = "On this page"
    panel.append(summary, outline)
    main.before(panel)
    const wide = matchMedia("(min-width: 1200px)")
    const adjust = () => { panel.open = wide.matches }
    adjust()
    wide.addEventListener("change", adjust)
    outline.addEventListener("click", event => {
        if (!wide.matches && event.target.closest("a[href]")) panel.open = false
    })

    const links = [...outline.querySelectorAll("a[href]")]
    if (links.length > 12) {
        const filter = document.createElement("input")
        filter.type = "search"
        const settings = []
        if (main.querySelector("#configuration-sections")) {
            let section
            for (const item of main.querySelectorAll("h2, h3, h4, tbody tr")) {
                if (item.tagName !== "TR") {
                    section = item
                    continue
                }
                const key = item.cells[0].querySelector("code")
                if (!key || !section) continue
                const name = key.textContent
                const group = section.querySelector("code")?.textContent || section.textContent
                item.id = "setting-" + section.id + "-" + name.replace(/[^a-zA-Z0-9_-]/g, "-")
                item.tabIndex = -1
                const link = document.createElement("a")
                link.href = "#" + item.id
                link.textContent = name + " · " + group
                link.hidden = true
                settings.push(link)
            }
            outline.prepend(...settings)
        }
        filter.placeholder = settings.length ? "Headings or settings…" : "Filter headings…"
        filter.setAttribute("aria-label", settings.length ? "Filter headings and settings" : "Filter headings on this page")
        const empty = document.createElement("span")
        empty.textContent = settings.length ? "No matching headings or settings" : "No matching headings"
        empty.setAttribute("role", "status")
        empty.hidden = true
        filter.addEventListener("input", () => {
            const term = filter.value.trim().toLowerCase()
            for (const link of links) {
                link.parentElement.hidden = !link.textContent.toLowerCase().includes(term)
            }
            for (const link of settings) {
                link.hidden = !term || !link.textContent.toLowerCase().includes(term)
            }
            empty.hidden = settings.some(link => !link.hidden) || links.some(link => !link.parentElement.hidden)
            outline.scrollTop = 0
        })
        filter.addEventListener("keydown", event => {
            if (event.key === "Enter") {
                const match = settings.find(link => !link.hidden) || links.find(link => !link.parentElement.hidden)
                match?.click()
            }
        })
        outline.before(filter, empty)
    }

    const capture = main.querySelector("#the-help-screen + pre")
    if (capture) {
        const details = document.createElement("details")
        const label = document.createElement("summary")
        label.textContent = "Full /help output"
        capture.before(details)
        details.append(label, capture)
        let wasOpen
        window.addEventListener("beforeprint", () => {
            wasOpen = details.open
            details.open = true
        })
        window.addEventListener("afterprint", () => { details.open = wasOpen })
        for (const code of main.querySelectorAll("td:first-child > code:last-child")) {
            const entry = links.find(link => link.textContent === code.textContent)
            if (entry) {
                const jump = document.createElement("a")
                jump.href = entry.hash
                code.replaceWith(jump)
                jump.append(code)
            }
        }
    }
})
