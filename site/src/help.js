import './help.css';
import guide from '../../docs/user-guide.md?raw';
import manifest from '../../Cargo.toml?raw';

const sources = import.meta.glob('../../docs/help/*.md', { eager: true, query: '?raw', import: 'default' });
const topics = new Map();
const navigation = document.querySelector('nav');
const article = document.querySelector('article');
const version = /^version = "([^"]+)"/m.exec(manifest)?.[1];
document.querySelector('#version').textContent = version ? `Help · ${version}` : 'Help';

function element(tag, text) {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}

function topicBlock(body) {
  const heading = /^(#{2,3}) ([^\n]+)$/.exec(body);
  if (heading) return element(`h${heading[1].length}`, heading[2]);

  const link = /^\[([^\]]+)\]\((https:\/\/[^\s)]+)\)$/.exec(body);
  if (link) {
    const paragraph = element('p', '');
    const anchor = element('a', link[1]);
    anchor.href = link[2];
    paragraph.append(anchor);
    return paragraph;
  }

  const unordered = body.startsWith('- ');
  const marker = unordered ? /^- (.+)$/ : /^\d+\. (.+)$/;
  const items = body.split('\n').map(line => marker.exec(line));
  if (items.every(Boolean)) {
    const list = element(unordered ? 'ul' : 'ol', '');
    list.append(...items.map(item => element('li', item[1])));
    return list;
  }

  return element('p', body);
}

let list;
for (const line of guide.split('\n')) {
  if (line === '<!-- BEGIN GENERATED SHORTCUTS -->') break;
  if (line.startsWith('## ') && !line.includes('Keyboard shortcuts')) {
    navigation.append(element('h2', line.slice(3)));
    list = element('ul', '');
    navigation.append(list);
  }
  const link = /^- \[([^\]]+)\]\(help\/([a-z-]+)\.md\)$/.exec(line);
  if (!link) continue;
  const [, title, id] = link;
  const source = sources[`../../docs/help/${id}.md`];
  if (!source) continue;
  topics.set(id, source);
  const anchor = element('a', title);
  anchor.href = `#${id}`;
  const li = element('li', '');
  li.append(anchor);
  list.append(li);
}

function showTopic(moveFocus) {
  const [requested, section] = window.location.hash.slice(1).split('/');
  const id = topics.has(requested) ? requested : 'import';
  const [heading, ...paragraphs] = topics.get(id).trim().split(/\n\n+/);
  const title = heading.replace(/^# /, '');
  const blocks = paragraphs.filter(body => !body.startsWith('<!--')).map(topicBlock);
  article.replaceChildren(element('h1', title), ...blocks);
  let destination;
  if (id === 'settings') {
    const sections = element('nav', '');
    sections.className = 'help-sections';
    sections.setAttribute('aria-label', 'Settings sections');
    for (const heading of article.querySelectorAll('h2')) {
      const slug = heading.textContent.toLowerCase().replaceAll(' ', '-');
      heading.id = `settings-${slug}`;
      heading.tabIndex = -1;
      const link = element('a', heading.textContent);
      link.href = `#settings/${slug}`;
      sections.append(link);
      if (slug === section) destination = heading;
    }
    article.firstElementChild.after(sections);
  }
  for (const link of navigation.querySelectorAll('a')) {
    if (link.hash === `#${id}`) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  document.title = `${title} · Laika Help`;
  if (destination) {
    destination.scrollIntoView();
    if (moveFocus) destination.focus({ preventScroll: true });
  } else if (moveFocus) article.focus();
}

window.addEventListener('hashchange', () => showTopic(true));
showTopic(false);
